//! Application service specs over in-memory port fakes — the hexagon exercised
//! exactly as the real adapters will drive it.

// Test fakes may unwrap/expect/index: fixed synthetic inputs, not hostile
// data (the SecOutfall precedent).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    sync::{
        Arc,
        Mutex,
    },
};

use amtracker_core::{
    config::{
        TargetConfig,
        TargetKind,
        TrackerConfig,
    },
    domain::{
        utc_day,
        BrowseError,
        Category,
        FetchOutcome,
        ItemDayRow,
        ItemRef,
        ListingKind,
        ListingQuery,
        ListingSortKey,
        NewSnapshot,
        NewWatchlistEntry,
        PayloadKind,
        SnapshotMeta,
        SnapshotStatus,
        Span,
        TargetId,
        TimeLeftBand,
    },
    error::{
        CycleError,
        SourceError,
        StoreError,
    },
    fold::DayFold,
    ports::{
        AlertEventRepository,
        AlertRuleRepository,
        AuctionSourcePort,
        ClockPort,
        MetricsCacheRepository,
        PriceHistoryRepository,
        SalesRepository,
        SnapshotRepository,
        WatchlistRepository,
    },
    services::{
        cycle::{
            CycleOutcome,
            IngestCycleService,
        },
        opportunity::{
            OpportunityService,
            OpportunitySort,
            ValueSource,
        },
        snapshot_browse::SnapshotBrowseService,
        watchlist::WatchlistService,
    },
};

// ------------------------------------------------------------------ helpers

fn target() -> TargetConfig {
    TargetConfig {
        id: TargetId("us-4".into()),
        kind: TargetKind::BlizzardConnectedRealm { region: "us".into(), connected_realm_id: 4 },
        auth: None,
        poll: amtracker_core::config::PollConfig { commodities_secs: 3600, auctions_secs: 1800 },
        flavor: amtracker_core::domain::Flavor::default(),
    }
}

fn listing(
    auction_id: i64,
    item: &ItemRef,
    price: i64,
    qty: i64,
) -> amtracker_core::domain::NormalizedListing {
    amtracker_core::domain::NormalizedListing {
        auction_id,
        item_ref: item.clone(),
        kind: ListingKind::Commodity,
        quantity: qty,
        unit_price: price,
        bid: None,
        time_left: TimeLeftBand::VeryLong,
        context: None,
        bonus_lists: Vec::new(),
    }
}

fn item(id: i64) -> ItemRef {
    ItemRef::Item { item_id: id }
}

fn payload(listings: Vec<amtracker_core::domain::NormalizedListing>) -> FetchOutcome {
    FetchOutcome::Payload(amtracker_core::domain::FetchedPayload {
        kind: PayloadKind::Commodities,
        source_last_modified: None,
        listings,
        dropped_count: 0,
        dropped_reasons: BTreeMap::new(),
        raw: b"raw".to_vec(),
    })
}

type FoldKey = (TargetId, ItemRef, i64, Category);

struct FakeSource {
    outcomes: Mutex<Vec<Result<FetchOutcome, SourceError>>>,
    conditional_gets: Mutex<Vec<Option<i64>>>,
}

impl FakeSource {
    fn new(outcomes: Vec<Result<FetchOutcome, SourceError>>) -> Self {
        Self {
            outcomes: Mutex::new(outcomes.into_iter().collect()),
            conditional_gets: Mutex::new(Vec::new()),
        }
    }

    fn conditional_gets(&self) -> Vec<Option<i64>> {
        self.conditional_gets.lock().unwrap().clone()
    }
}

impl AuctionSourcePort for FakeSource {
    fn fetch(
        &self,
        _target: &TargetConfig,
        _kind: PayloadKind,
        if_modified_since: Option<i64>,
    ) -> Result<FetchOutcome, SourceError> {
        self.conditional_gets.lock().unwrap().push(if_modified_since);
        self.outcomes.lock().unwrap().pop().expect("scripted source outcome missing")
    }
}

#[derive(Default)]
struct FakeSnapshotsInner {
    /// Newest snapshot per (target, kind) — the freshness gate is per kind,
    /// so the fake must scope its reads the way the real store does.
    latest: HashMap<(TargetId, PayloadKind), SnapshotMeta>,
    /// Every recorded snapshot by id (the browse viewer's pinned reads).
    metas: HashMap<i64, SnapshotMeta>,
    /// Recorded listings per snapshot id, in record order.
    listings: HashMap<i64, Vec<amtracker_core::domain::NormalizedListing>>,
    raws: Vec<Vec<u8>>,
    listing_counts: Vec<u64>,
    next_id: i64,
}

struct FakeSnapshots {
    inner: Mutex<FakeSnapshotsInner>,
}

impl FakeSnapshots {
    fn new() -> Self {
        Self { inner: Mutex::new(FakeSnapshotsInner::default()) }
    }

    /// Listing summary of one recorded snapshot, derived from its listings —
    /// the reference semantics the store's `snapshot_item_floor` rows publish,
    /// `p05` included (nearest rank, one sample per listing).
    fn summary(&self, snapshot_id: i64) -> HashMap<ItemRef, amtracker_core::domain::SnapshotFloor> {
        let inner = self.inner.lock().unwrap();
        let mut out: HashMap<ItemRef, amtracker_core::domain::SnapshotFloor> = HashMap::new();
        let mut prices: HashMap<ItemRef, Vec<i64>> = HashMap::new();
        for listing in inner.listings.get(&snapshot_id).into_iter().flatten() {
            let floor = out.entry(listing.item_ref.clone()).or_insert(
                amtracker_core::domain::SnapshotFloor {
                    floor_price: listing.unit_price,
                    floor_qty: 0,
                    listing_count: 0,
                    qty_sum: 0,
                    p05: None,
                },
            );
            if listing.unit_price < floor.floor_price {
                floor.floor_price = listing.unit_price;
                floor.floor_qty = 0;
            }
            if listing.unit_price == floor.floor_price {
                floor.floor_qty += listing.quantity;
            }
            floor.listing_count += 1;
            floor.qty_sum += listing.quantity;
            prices.entry(listing.item_ref.clone()).or_default().push(listing.unit_price);
        }
        for (item, floor) in &mut out {
            let Some(samples) = prices.get_mut(item) else {
                continue;
            };
            samples.sort_unstable();
            let rank = amtracker_core::metrics::nearest_rank(
                i64::try_from(samples.len()).unwrap_or(1),
                0.05,
            );
            floor.p05 = samples.get(rank - 1).copied();
        }
        out
    }
}

impl SnapshotRepository for FakeSnapshots {
    fn record(
        &self,
        snapshot: &amtracker_core::domain::NewSnapshot,
        listings: &[amtracker_core::domain::NormalizedListing],
        raw: &[u8],
    ) -> Result<i64, StoreError> {
        let mut inner = self.inner.lock().unwrap();
        inner.next_id += 1;
        let id = inner.next_id;
        let meta = SnapshotMeta {
            id,
            target: snapshot.target.clone(),
            kind: snapshot.kind,
            fetched_at: snapshot.fetched_at,
            source_last_modified: snapshot.source_last_modified,
            entry_count: snapshot.entry_count,
            dropped_count: snapshot.dropped_count,
            dropped_reasons: snapshot.dropped_reasons.clone(),
            status: snapshot.status,
        };
        inner.latest.insert((snapshot.target.clone(), snapshot.kind), meta.clone());
        inner.metas.insert(id, meta);
        inner.listings.insert(id, listings.to_vec());
        inner.raws.push(raw.to_vec());
        inner.listing_counts.push(listings.len() as u64);
        Ok(id)
    }

    fn latest(
        &self,
        target: &TargetId,
        kind: PayloadKind,
    ) -> Result<Option<SnapshotMeta>, StoreError> {
        Ok(self.inner.lock().unwrap().latest.get(&(target.clone(), kind)).cloned())
    }

    fn list_recent(
        &self,
        _target: &TargetId,
        _kind: PayloadKind,
        limit: usize,
    ) -> Result<Vec<SnapshotMeta>, StoreError> {
        let inner = self.inner.lock().unwrap();
        Ok(inner.latest.values().take(limit).cloned().collect())
    }

    fn snapshot_by_id(&self, id: i64) -> Result<Option<SnapshotMeta>, StoreError> {
        Ok(self.inner.lock().unwrap().metas.get(&id).cloned())
    }

    fn listings_page(
        &self,
        _flavor: &amtracker_core::domain::Flavor,
        snapshot_id: i64,
        query: &amtracker_core::domain::ListingQuery,
    ) -> Result<amtracker_core::domain::ListingPage, StoreError> {
        use amtracker_core::domain::{
            ListingPage,
            ListingRow,
            ListingSortKey,
            LISTING_PAGE_SIZE,
        };
        let inner = self.inner.lock().unwrap();
        let mut rows: Vec<ListingRow> = inner
            .listings
            .get(&snapshot_id)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|listing| ListingRow {
                auction_id: listing.auction_id,
                item: listing.item_ref,
                quantity: listing.quantity,
                unit_price: listing.unit_price,
                bid: listing.bid,
                time_left: listing.time_left,
                name: None,
                quality: None,
                item_level: None,
            })
            .collect();
        rows.retain(|row| {
            query.item_id.is_none_or(|id| match &row.item {
                ItemRef::Item { item_id } => *item_id == id,
                ItemRef::Pet { .. } => false,
            })
        });
        let total = u64::try_from(rows.len()).unwrap_or(u64::MAX);
        let sort_key = |row: &ListingRow| match query.sort {
            ListingSortKey::Price => row.unit_price,
            ListingSortKey::Quantity => row.quantity,
            ListingSortKey::TimeLeft => row.time_left.lower_bound_secs(),
        };
        rows.sort_by(|a, b| {
            let ord = (sort_key(a), a.auction_id).cmp(&(sort_key(b), b.auction_id));
            if query.desc {
                ord.reverse()
            } else {
                ord
            }
        });
        let pages = u32::try_from(total.div_ceil(u64::try_from(LISTING_PAGE_SIZE).unwrap_or(1)))
            .unwrap_or(u32::MAX);
        let page = query.page.max(1).min(pages.max(1));
        let skip = usize::try_from(
            u64::from(page - 1) * u64::try_from(LISTING_PAGE_SIZE).unwrap_or(u64::MAX),
        )
        .unwrap_or(usize::MAX);
        let rows = rows.into_iter().skip(skip).take(LISTING_PAGE_SIZE).collect();
        Ok(ListingPage { rows, total, page, pages })
    }

    fn floors(
        &self,
        _target: &TargetId,
        _kind: PayloadKind,
        snapshot_id: i64,
    ) -> Result<HashMap<ItemRef, amtracker_core::domain::SnapshotFloor>, StoreError> {
        Ok(self.summary(snapshot_id))
    }

    fn floor(
        &self,
        _target: &TargetId,
        item: &ItemRef,
        snapshot_id: i64,
    ) -> Result<Option<amtracker_core::domain::SnapshotFloor>, StoreError> {
        Ok(self.summary(snapshot_id).remove(item))
    }

    fn listings_for_item(
        &self,
        target: &TargetId,
        item: &ItemRef,
        kind: PayloadKind,
        snapshot_id: i64,
    ) -> Result<Vec<amtracker_core::domain::SnapshotListing>, StoreError> {
        let inner = self.inner.lock().unwrap();
        // The previous snapshot of the same target/kind is what a listing can
        // already have been seen in — the fake's sighting bookkeeping.
        let previous = inner
            .metas
            .values()
            .filter(|meta| meta.target == *target && meta.kind == kind && meta.id < snapshot_id)
            .max_by_key(|meta| meta.id);
        let fetched_at = inner.metas.get(&snapshot_id).map_or(0, |meta| meta.fetched_at);
        let first_seen = |auction_id: i64| {
            let earlier = previous.filter(|meta| {
                inner
                    .listings
                    .get(&meta.id)
                    .is_some_and(|rows| rows.iter().any(|row| row.auction_id == auction_id))
            });
            earlier.map_or((snapshot_id, fetched_at), |meta| (meta.id, meta.fetched_at))
        };
        Ok(inner
            .listings
            .get(&snapshot_id)
            .into_iter()
            .flatten()
            .filter(|listing| &listing.item_ref == item)
            .map(|listing| {
                let (first_seen_snapshot, first_seen_at) = first_seen(listing.auction_id);
                amtracker_core::domain::SnapshotListing {
                    auction_id: listing.auction_id,
                    unit_price: listing.unit_price,
                    quantity: listing.quantity,
                    first_seen_snapshot: Some(first_seen_snapshot),
                    first_seen_at: Some(first_seen_at),
                }
            })
            .collect())
    }

    fn snapshot_class_summary(
        &self,
        _flavor: &amtracker_core::domain::Flavor,
        _snapshot_id: i64,
    ) -> Result<Vec<amtracker_core::domain::ClassSummary>, StoreError> {
        Ok(Vec::new())
    }
}

#[derive(Default)]
struct FakeHistory {
    folds: Mutex<HashMap<FoldKey, DayFold>>,
    /// Rows served by `item_day_rows_for_item` (filtered by item and
    /// `since_day`).
    item_rows: Mutex<Vec<ItemDayRow>>,
}

impl PriceHistoryRepository for FakeHistory {
    fn load_fold(
        &self,
        target: &TargetId,
        item: &ItemRef,
        day: i64,
        category: amtracker_core::domain::Category,
    ) -> Result<Option<DayFold>, StoreError> {
        Ok(self.folds.lock().unwrap().get(&(target.clone(), item.clone(), day, category)).cloned())
    }

    fn save_fold(
        &self,
        target: &TargetId,
        item: &ItemRef,
        day: i64,
        category: amtracker_core::domain::Category,
        fold: &DayFold,
    ) -> Result<(), StoreError> {
        self.folds
            .lock()
            .unwrap()
            .insert((target.clone(), item.clone(), day, category), fold.clone());
        Ok(())
    }

    fn prune_raw_before(&self, _target: &TargetId, _day: i64) -> Result<u64, StoreError> {
        Ok(0)
    }

    fn items_with_data(
        &self,
        _target: &TargetId,
        _since_day: i64,
        _category: amtracker_core::domain::Category,
    ) -> Result<Vec<ItemRef>, StoreError> {
        Ok(Vec::new())
    }

    fn item_day_rows(
        &self,
        _target: &TargetId,
        _since_day: i64,
        _category: amtracker_core::domain::Category,
    ) -> Result<Vec<amtracker_core::domain::ItemDayRow>, StoreError> {
        Ok(Vec::new())
    }

    fn item_day_rows_for_item(
        &self,
        _target: &TargetId,
        item: &ItemRef,
        since_day: i64,
        _category: amtracker_core::domain::Category,
    ) -> Result<Vec<amtracker_core::domain::ItemDayRow>, StoreError> {
        let rows = self.item_rows.lock().unwrap();
        Ok(rows.iter().filter(|row| &row.item == item && row.day >= since_day).cloned().collect())
    }
}

#[derive(Default)]
struct FakeCache {
    invalidations: Mutex<usize>,
    targeted: Mutex<Vec<Vec<ItemRef>>>,
}

impl FakeCache {
    fn targeted(&self) -> Vec<Vec<ItemRef>> {
        self.targeted.lock().unwrap().clone()
    }
}

impl MetricsCacheRepository for FakeCache {
    fn get(
        &self,
        _target: &TargetId,
        _item: &ItemRef,
        _category: amtracker_core::domain::Category,
        _span: amtracker_core::domain::Span,
    ) -> Result<Option<amtracker_core::domain::CachedBlock>, StoreError> {
        Ok(None)
    }

    fn put(
        &self,
        _target: &TargetId,
        _item: &ItemRef,
        _category: amtracker_core::domain::Category,
        _span: amtracker_core::domain::Span,
        _block: &amtracker_core::domain::MetricBlock,
        _computed_at: i64,
    ) -> Result<(), StoreError> {
        Ok(())
    }

    fn invalidate(&self, _target: &TargetId) -> Result<(), StoreError> {
        *self.invalidations.lock().unwrap() += 1;
        Ok(())
    }

    fn invalidate_items(
        &self,
        _target: &TargetId,
        _category: amtracker_core::domain::Category,
        items: &[ItemRef],
    ) -> Result<(), StoreError> {
        self.targeted.lock().unwrap().push(items.to_vec());
        Ok(())
    }
}

#[derive(Default)]
struct FakeSales {
    observes: Mutex<usize>,
    closes: Mutex<usize>,
    credits: Mutex<Vec<amtracker_core::domain::SaleCredit>>,
    /// Optional per-item rates served by `sale_rate` (default: none).
    rates: Mutex<HashMap<ItemRef, f64>>,
    /// Optional per-item units served by `qty_sold` (default: none).
    units: Mutex<HashMap<ItemRef, i64>>,
    /// Optional per-item ledger recency served by `sale_recency` (default:
    /// none — never sold).
    recencies: Mutex<HashMap<ItemRef, amtracker_core::domain::SaleRecency>>,
}

impl FakeSales {
    fn with_credits(credits: Vec<amtracker_core::domain::SaleCredit>) -> Self {
        Self {
            observes: Mutex::new(0),
            closes: Mutex::new(0),
            credits: Mutex::new(credits),
            rates: Mutex::new(HashMap::new()),
            units: Mutex::new(HashMap::new()),
            recencies: Mutex::new(HashMap::new()),
        }
    }
}

impl SalesRepository for FakeSales {
    fn observe(
        &self,
        _target: &TargetId,
        _kind: amtracker_core::domain::PayloadKind,
        _listings: &[amtracker_core::domain::NormalizedListing],
        _snapshot_id: i64,
        _at: i64,
    ) -> Result<(), StoreError> {
        *self.observes.lock().unwrap() += 1;
        Ok(())
    }

    fn close_missing(
        &self,
        _target: &TargetId,
        _kind: amtracker_core::domain::PayloadKind,
        _snapshot_id: i64,
        _at: i64,
    ) -> Result<Vec<amtracker_core::domain::SaleCredit>, StoreError> {
        *self.closes.lock().unwrap() += 1;
        Ok(self.credits.lock().unwrap().clone())
    }

    fn sale_rate(
        &self,
        _target: &TargetId,
        item: &ItemRef,
        _days: i64,
        _category: amtracker_core::domain::Category,
    ) -> Result<Option<f64>, StoreError> {
        Ok(self.rates.lock().unwrap().get(item).copied())
    }

    fn qty_sold(
        &self,
        _target: &TargetId,
        item: &ItemRef,
        _days: i64,
        _category: amtracker_core::domain::Category,
    ) -> Result<Option<i64>, StoreError> {
        Ok(self.units.lock().unwrap().get(item).copied())
    }

    fn sale_recency(
        &self,
        _target: &TargetId,
        item: &ItemRef,
        _category: amtracker_core::domain::Category,
    ) -> Result<Option<amtracker_core::domain::SaleRecency>, StoreError> {
        Ok(self.recencies.lock().unwrap().get(item).copied())
    }
}

struct FixedClock(i64);

impl ClockPort for FixedClock {
    fn now(&self) -> i64 {
        self.0
    }
}

// ------------------------------------------------------------------ tests

#[test]
fn ingest_cycle_folds_unique_auctions_and_records_the_snapshot() {
    let item1 = item(1);
    let item2 = item(2);
    let source = Arc::new(FakeSource::new(vec![Ok(FetchOutcome::Payload(
        amtracker_core::domain::FetchedPayload {
            kind: PayloadKind::Commodities,
            source_last_modified: Some(999),
            listings: vec![
                listing(10, &item1, 100, 20),
                listing(11, &item1, 100, 5), // same price bucket
                listing(12, &item2, 900, 1),
                listing(10, &item1, 100, 4), // re-sight: last wins, not a new auction
            ],
            dropped_count: 1,
            dropped_reasons: BTreeMap::new(),
            raw: b"raw-bytes".to_vec(),
        },
    ))]));
    let snapshots = Arc::new(FakeSnapshots::new());
    let history = Arc::new(FakeHistory::default());
    let cache = Arc::new(FakeCache::default());
    let sales = Arc::new(FakeSales::with_credits(vec![amtracker_core::domain::SaleCredit {
        auction_id: 10,
        item: item1.clone(),
        quantity: 4,
        at: 1_000_000,
    }]));
    let clock = Arc::new(FixedClock(1_000_000)); // day 11

    let service = IngestCycleService::new(
        source.clone(),
        snapshots.clone(),
        history.clone(),
        cache.clone(),
        sales.clone(),
        clock,
    );
    let report = service.run_cycle(&target(), PayloadKind::Commodities).expect("cycle");

    assert_eq!(report.outcome, CycleOutcome::Fetched);
    assert_eq!(report.entries, 4);
    assert_eq!(report.dropped, 1);
    assert_eq!(report.snapshot_id, Some(1));
    assert_eq!(report.items_folded, 2);
    assert_eq!(report.sale_credits, 1, "credits from close_missing surface in the report");

    // conditional GET saw no previous snapshot
    assert_eq!(source.conditional_gets(), vec![None]);
    assert_eq!(*sales.observes.lock().unwrap(), 1);
    assert_eq!(*sales.closes.lock().unwrap(), 1);

    let stored = snapshots.inner.lock().unwrap();
    assert_eq!(
        stored
            .latest
            .get(&(TargetId("us-4".into()), PayloadKind::Commodities))
            .expect("snapshot recorded")
            .entry_count,
        4
    );
    assert_eq!(stored.raws[0], b"raw-bytes".to_vec());
    assert_eq!(stored.listing_counts[0], 4, "listings persist with the snapshot");
    drop(stored);

    let folds = history.folds.lock().unwrap();
    let day = amtracker_core::domain::utc_day(1_000_000);
    let item1_fold = folds
        .get(&(TargetId("us-4".into()), item1.clone(), day, Category::Commodity))
        .expect("item 1 fold saved");
    assert_eq!(item1_fold.len(), 2, "re-sighted auction folds into one entry");
    let item2_fold = folds
        .get(&(TargetId("us-4".into()), item2.clone(), day, Category::Commodity))
        .expect("item 2 fold saved");
    assert_eq!(item2_fold.len(), 1);

    assert_eq!(*cache.invalidations.lock().unwrap(), 1, "fetched data invalidates the cache");
}

#[test]
fn ingest_cycle_passes_conditional_timestamp_and_handles_304() {
    let snapshots = Arc::new(FakeSnapshots::new());
    // Seed a previous snapshot so the cycle sends If-Modified-Since.
    snapshots
        .record(
            &amtracker_core::domain::NewSnapshot {
                target: TargetId("us-4".into()),
                kind: PayloadKind::Commodities,
                fetched_at: 500,
                source_last_modified: Some(500),
                entry_count: 1,
                dropped_count: 0,
                dropped_reasons: BTreeMap::new(),
                status: SnapshotStatus::Ok,
            },
            &[],
            b"old".as_slice(),
        )
        .expect("seed");

    let source = Arc::new(FakeSource::new(vec![Ok(FetchOutcome::NotModified)]));
    let history = Arc::new(FakeHistory::default());
    let cache = Arc::new(FakeCache::default());
    let sales = Arc::new(FakeSales::default());
    let clock = Arc::new(FixedClock(1_000));
    let service = IngestCycleService::new(
        source.clone(),
        snapshots,
        history,
        cache.clone(),
        sales.clone(),
        clock,
    );

    let report = service.run_cycle(&target(), PayloadKind::Commodities).expect("cycle");

    assert_eq!(report.outcome, CycleOutcome::NotModified);
    assert_eq!(report.snapshot_id, None);
    assert_eq!(source.conditional_gets(), vec![Some(500)]);
    assert_eq!(*cache.invalidations.lock().unwrap(), 0, "304 must not invalidate");
    assert_eq!(*sales.observes.lock().unwrap(), 0, "304 must not touch sell-through");
    assert_eq!(report.sale_credits, 0);
}

/// Same-day cycles touch only the items they folded or credited: the cache
/// drops exactly those blocks and keeps the rest of the target's memoized
/// entries (the full sweep is reserved for day rolls).
#[test]
fn second_same_day_cycle_targets_the_affected_items_only() {
    let item1 = item(1);
    let item9 = item(9);
    // FakeSource pops outcomes from the back: cycle 2's payload first.
    let source = Arc::new(FakeSource::new(vec![
        Ok(payload(vec![listing(20, &item1, 100, 2)])),
        Ok(payload(vec![listing(10, &item1, 100, 1)])),
    ]));
    let snapshots = Arc::new(FakeSnapshots::new());
    let history = Arc::new(FakeHistory::default());
    let cache = Arc::new(FakeCache::default());
    // Every cycle's close_missing credits the same vanished item: its cache
    // rows must go too, even though it never appears in the new snapshots.
    let sales = Arc::new(FakeSales::with_credits(vec![amtracker_core::domain::SaleCredit {
        auction_id: 3,
        item: item9.clone(),
        quantity: 1,
        at: 1_030_000,
    }]));
    let clock = MutableClock::new(1_000_000); // day 11
    let service =
        IngestCycleService::new(source, snapshots, history, cache.clone(), sales, clock.clone());

    service.run_cycle(&target(), PayloadKind::Commodities).expect("cycle 1");
    assert_eq!(*cache.invalidations.lock().unwrap(), 1, "first cycle sweeps");
    assert!(cache.targeted().is_empty(), "the sweep is not item-targeted");

    clock.advance(30_000); // still day 11
    let report = service.run_cycle(&target(), PayloadKind::Commodities).expect("cycle 2");

    assert_eq!(*cache.invalidations.lock().unwrap(), 1, "same day: no second sweep");
    let targeted = cache.targeted();
    assert_eq!(targeted.len(), 1, "one targeted drop");
    assert_eq!(targeted[0].len(), 2, "folded item + sale-credited item");
    assert!(targeted[0].contains(&item1));
    assert!(targeted[0].contains(&item9));
    assert_eq!(report.sale_credits, 1);
}

/// The rolling span windows slide at UTC day boundaries — a change no
/// per-item rule can see — so the first cycle after a day roll sweeps the
/// whole target cache instead of dropping individual items.
#[test]
fn the_first_cycle_after_a_day_roll_sweeps_the_whole_target_cache() {
    let item1 = item(1);
    // FakeSource pops outcomes from the back: cycle 2's payload first.
    let source = Arc::new(FakeSource::new(vec![
        Ok(payload(vec![listing(20, &item1, 100, 2)])),
        Ok(payload(vec![listing(10, &item1, 100, 1)])),
    ]));
    let snapshots = Arc::new(FakeSnapshots::new());
    let history = Arc::new(FakeHistory::default());
    let cache = Arc::new(FakeCache::default());
    let clock = MutableClock::new(1_000_000); // day 11
    let service = IngestCycleService::new(
        source,
        snapshots,
        history,
        cache.clone(),
        Arc::new(FakeSales::default()),
        clock.clone(),
    );

    service.run_cycle(&target(), PayloadKind::Commodities).expect("cycle 1");
    assert_eq!(*cache.invalidations.lock().unwrap(), 1, "first cycle sweeps");

    clock.advance(100_000); // day 12: the windows slid
    service.run_cycle(&target(), PayloadKind::Commodities).expect("cycle 2");

    assert_eq!(*cache.invalidations.lock().unwrap(), 2, "day roll sweeps again");
    assert!(cache.targeted().is_empty(), "the sweep is not item-targeted");
}

#[test]
fn ingest_cycle_maps_source_errors_without_touching_storage() {
    let source = Arc::new(FakeSource::new(vec![Err(SourceError::Http("boom".into()))]));
    let snapshots = Arc::new(FakeSnapshots::new());
    let history = Arc::new(FakeHistory::default());
    let clock = Arc::new(FixedClock(0));
    let service = IngestCycleService::new(
        source,
        snapshots.clone(),
        history,
        Arc::new(FakeCache::default()),
        Arc::new(FakeSales::default()),
        clock,
    );

    let error = service.run_cycle(&target(), PayloadKind::Auctions).expect_err("must fail");
    assert!(matches!(error, CycleError::Source(_)));
    assert!(snapshots.inner.lock().unwrap().latest.is_empty(), "failed cycle writes nothing");
}

#[derive(Default)]
struct FakeWatchlist {
    entries: Mutex<Vec<amtracker_core::domain::WatchlistEntry>>,
}

impl WatchlistRepository for FakeWatchlist {
    fn add(
        &self,
        entry: &NewWatchlistEntry,
    ) -> Result<amtracker_core::domain::WatchlistEntry, StoreError> {
        let mut entries = self.entries.lock().unwrap();
        if entries.iter().any(|e| e.target == entry.target && e.item == entry.item) {
            return Err(StoreError::Conflict("already watched".into()));
        }
        let stored = amtracker_core::domain::WatchlistEntry {
            target: entry.target.clone(),
            item: entry.item.clone(),
            note: entry.note.clone(),
            added_at: 77,
        };
        entries.push(stored.clone());
        Ok(stored)
    }

    fn remove(&self, target: &TargetId, item: &ItemRef) -> Result<bool, StoreError> {
        let mut entries = self.entries.lock().unwrap();
        let before = entries.len();
        entries.retain(|e| !(e.target == *target && e.item == *item));
        Ok(entries.len() != before)
    }

    fn list(
        &self,
        target: &TargetId,
    ) -> Result<Vec<amtracker_core::domain::WatchlistEntry>, StoreError> {
        Ok(self.entries.lock().unwrap().iter().filter(|e| e.target == *target).cloned().collect())
    }
}

#[test]
fn watchlist_service_adds_lists_and_rejects_duplicates() {
    let repo = Arc::new(FakeWatchlist::default());
    let service = WatchlistService::new(repo.clone(), Arc::new(FixedClock(77)));
    let target = TargetId("us-4".into());
    let pet = ItemRef::Pet { species: 2546, level: 1, quality: 3, breed: 11 };

    let added = service.add(&target, pet.clone(), Some("rare pet".into())).expect("add");
    assert_eq!(added.item, pet);
    assert_eq!(added.added_at, 77);

    let duplicate = service.add(&target, pet.clone(), None);
    assert!(matches!(duplicate, Err(StoreError::Conflict(_))));

    assert_eq!(service.list(&target).expect("list").len(), 1);
    assert!(service.remove(&target, &pet).expect("remove"));
    assert!(!service.remove(&target, &pet).expect("remove again"));
    assert_eq!(service.list(&target).expect("list").len(), 0);
}

#[test]
fn watchlist_report_joins_blocks_rates_and_trends_positionally() {
    let today = 1_000_000; // utc day 11
    let item1 = item(1);
    let pet = ItemRef::Pet { species: 2546, level: 1, quality: 3, breed: 11 };

    let watchlist = Arc::new(FakeWatchlist::default());
    watchlist
        .add(&NewWatchlistEntry {
            target: TargetId("us-4".into()),
            item: item1.clone(),
            note: Some("flip candidate".into()),
        })
        .expect("add item");
    watchlist
        .add(&NewWatchlistEntry { target: TargetId("us-4".into()), item: pet.clone(), note: None })
        .expect("add pet");

    // One fold per day for the last 7 days at price 100; the pet has none.
    let history = Arc::new(FakeHistory::default());
    for offset in 0..7 {
        let mut fold = DayFold::new(item1.clone());
        fold.apply(&[listing(offset, &item1, 100, 1)]);
        history
            .save_fold(
                &TargetId("us-4".into()),
                &item1,
                utc_day(today) - offset,
                Category::Commodity,
                &fold,
            )
            .expect("save fold");
    }
    // Trend rows: one inside the 30-day window, one far outside it.
    *history.item_rows.lock().unwrap() = vec![
        ItemDayRow {
            item: item1.clone(),
            category: Category::Commodity,
            day: utc_day(today),
            listing_count: 1,
            qty_sum: 1,
            min: 90,
            min_qty: 1,
            p05: 90,
            median: 100,
            qty_median: 100,
            mad: 0,
        },
        ItemDayRow {
            item: item1.clone(),
            category: Category::Commodity,
            day: utc_day(today) - 40,
            listing_count: 1,
            qty_sum: 1,
            min: 500,
            min_qty: 1,
            p05: 500,
            median: 500,
            qty_median: 500,
            mad: 0,
        },
    ];

    let sales = Arc::new(FakeSales::default());
    sales.rates.lock().unwrap().insert(item1.clone(), 0.5);
    let metrics = Arc::new(amtracker_core::services::metrics::MetricsService::new(
        history.clone(),
        Arc::new(FakeCache::default()),
        sales.clone(),
        Arc::new(FixedClock(today)),
    ));
    let report_service = amtracker_core::services::watchlist_report::WatchlistReportService::new(
        watchlist,
        metrics,
        sales,
        history,
        Arc::new(FixedClock(today)),
    );

    let report = report_service
        .report(&TargetId("us-4".into()), Category::Commodity, &[Span::D1, Span::D7], 14, 30)
        .expect("report");
    assert_eq!(report.len(), 2);

    // Entry order follows the watchlist; blocks align with the spans.
    let first = &report[0];
    assert_eq!(first.entry.item, item1);
    assert_eq!(first.blocks.len(), 2);
    let d1 = first.blocks[0].as_ref().expect("d1 block");
    let d7 = first.blocks[1].as_ref().expect("d7 block");
    assert_eq!(d1.n, 1);
    assert_eq!(d1.median, 100);
    assert_eq!(d7.n, 7);
    assert_eq!(d7.median, 100);
    assert_eq!(first.sale_rate, Some(0.5));
    // The 40-day-old trend row is outside the 30-day window.
    assert_eq!(first.trend.len(), 1);
    assert_eq!(first.trend[0].median, 100);

    // The pet has no folds, no sales and no trend rows — all `None`, but
    // still positionally present.
    let second = &report[1];
    assert_eq!(second.entry.item, pet);
    assert!(second.blocks.iter().all(Option::is_none));
    assert_eq!(second.sale_rate, None);
    assert_eq!(second.trend.len(), 0);
}

#[test]
#[allow(clippy::too_many_lines)] // one scenario told end to end
fn alert_evaluation_fires_records_cools_down_and_isolates_dispatch() {
    use amtracker_core::{
        domain::{
            AlertCondition,
            NewAlertRule,
        },
        ports::{
            AlertEventRepository,
            AlertRuleRepository,
        },
        services::alert::AlertEvaluationService,
    };

    let today = 1_000_000; // utc day 11
    let item1 = item(1);
    let empty_item = item(2); // never gets folds: no data → never fires
    let target = TargetId("us-4".into());

    let history = Arc::new(FakeHistory::default());
    let mut fold = DayFold::new(item1.clone());
    fold.apply(&[listing(1, &item1, 100, 1)]);
    history
        .save_fold(&target, &item1, utc_day(today), Category::Commodity, &fold)
        .expect("save fold");

    let events = Arc::new(FakeAlertEvents::default());
    let rules = Arc::new(FakeAlertRules {
        rules: Mutex::new(Vec::new()),
        next_id: Mutex::new(0),
        events: events.clone(),
    });
    rules
        .add(&NewAlertRule {
            target: target.clone(),
            item: item1.clone(),
            condition: AlertCondition::PriceBelow { copper: 150 },
            note: Some("cheap flip".into()),
        })
        .expect("add price rule");
    rules
        .add(&NewAlertRule {
            target: target.clone(),
            item: empty_item,
            condition: AlertCondition::PriceBelow { copper: 150 },
            note: None,
        })
        .expect("add no-data rule");

    let clock = MutableClock::new(today);
    let dispatched = Arc::new(RecordingDispatcher(Mutex::new(0)));
    let service = AlertEvaluationService::new(
        rules.clone(),
        events.clone(),
        Arc::new(amtracker_core::services::metrics::MetricsService::new(
            history.clone(),
            Arc::new(FakeCache::default()),
            Arc::new(FakeSales::default()),
            clock.clone(),
        )),
        Arc::new(FakeSales::default()),
        Arc::new(FakeSnapshots::new()),
        history.clone(),
        Some(dispatched.clone()),
        clock.clone(),
        0,
        1,
    );

    // First pass: the price rule fires (100 ≤ 150), the data-less one skips.
    let run = service.evaluate(&target, 21_600).expect("evaluate");
    assert_eq!(run.evaluated, 2);
    assert_eq!(run.fired, 1);
    assert_eq!(run.dispatched, 1);
    assert_eq!(*dispatched.0.lock().unwrap(), 1);
    let stored = events.recent(&target, 10).expect("recent");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].observed, Some(100.0));
    assert!(stored[0].message.contains("item 1"), "message identifies the item");
    // The fired rule's cooldown anchor is stamped.
    let listed = rules.list(&target).expect("list");
    assert_eq!(listed[0].last_fired_at, Some(today));

    // An immediate second pass is inside the cooldown: nothing fires again.
    let run = service.evaluate(&target, 21_600).expect("evaluate again");
    assert_eq!(run.fired, 0);

    // Past the cooldown the condition still holds, so it fires again — and a
    // failing dispatcher only counts failures, never breaks evaluation.
    clock.advance(21_601);
    let failing = AlertEvaluationService::new(
        rules.clone(),
        events.clone(),
        Arc::new(amtracker_core::services::metrics::MetricsService::new(
            history.clone(),
            Arc::new(FakeCache::default()),
            Arc::new(FakeSales::default()),
            clock.clone(),
        )),
        Arc::new(FakeSales::default()),
        Arc::new(FakeSnapshots::new()),
        history,
        Some(Arc::new(FailingDispatcher)),
        clock.clone(),
        0,
        1,
    );
    let run = failing.evaluate(&target, 21_600).expect("evaluate after cooldown");
    assert_eq!(run.fired, 1);
    assert_eq!(run.dispatched, 0);
    assert_eq!(run.dispatch_failures, 1);
    // The first failure's reason rides back for the caller to log.
    assert_eq!(run.first_dispatch_error.as_deref(), Some("alert endpoint answered 500"));
    assert_eq!(events.recent(&target, 10).expect("recent").len(), 2);

    // A target without rules evaluates to a quiet zero-run.
    let quiet = service.evaluate(&TargetId("eu-9".into()), 21_600).expect("evaluate empty");
    assert_eq!(quiet.evaluated, 0);
}

#[test]
fn days_since_last_sale_alert_fires_and_never_sold_never_fires() {
    use amtracker_core::{
        domain::{
            AlertCondition,
            NewAlertRule,
            SaleRecency,
        },
        ports::AlertEventRepository,
        services::alert::AlertEvaluationService,
    };

    let today = 1_000_000; // utc day 11
    let target = TargetId("us-4".into());
    let stale_item = item(3); // last sold 12 days ago
    let fresh_item = item(4); // sold today
    let never_sold = item(5);

    let history = Arc::new(FakeHistory::default());
    let events = Arc::new(FakeAlertEvents::default());
    let rules = Arc::new(FakeAlertRules {
        rules: Mutex::new(Vec::new()),
        next_id: Mutex::new(0),
        events: events.clone(),
    });
    let sales = Arc::new(FakeSales::default());
    sales.recencies.lock().unwrap().insert(
        stale_item.clone(),
        SaleRecency {
            last_sale_day: amtracker_core::domain::utc_day(today) - 12,
            closures_since: 7,
        },
    );
    sales.recencies.lock().unwrap().insert(
        fresh_item.clone(),
        SaleRecency { last_sale_day: amtracker_core::domain::utc_day(today), closures_since: 0 },
    );
    for item_ref in [&stale_item, &fresh_item, &never_sold] {
        rules
            .add(&NewAlertRule {
                target: target.clone(),
                item: item_ref.clone(),
                condition: AlertCondition::DaysSinceLastSaleAbove { days: 10 },
                note: None,
            })
            .expect("add rule");
    }

    let clock = MutableClock::new(today);
    let service = AlertEvaluationService::new(
        rules.clone(),
        events.clone(),
        Arc::new(amtracker_core::services::metrics::MetricsService::new(
            history.clone(),
            Arc::new(FakeCache::default()),
            sales.clone(),
            clock.clone(),
        )),
        sales,
        Arc::new(FakeSnapshots::new()),
        history,
        None,
        clock.clone(),
        0,
        1,
    );

    let run = service.evaluate(&target, 21_600).expect("evaluate");
    assert_eq!(run.evaluated, 3);
    assert_eq!(run.fired, 1, "only the 12-day-stale item fires");
    let stored = events.recent(&target, 10).expect("recent");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].observed, Some(12.0));
    assert!(stored[0].message.contains("12 days since last sale"), "{}", stored[0].message);
}

#[test]
fn stale_feed_snapshot_skips_rules_and_counts_them() {
    use amtracker_core::{
        domain::{
            AlertCondition,
            NewAlertRule,
            NewSnapshot,
            PayloadKind,
            SnapshotStatus,
        },
        ports::AlertEventRepository,
        services::alert::AlertEvaluationService,
    };

    let today = 1_000_000;
    let target = TargetId("us-4".into());
    let history = Arc::new(FakeHistory::default());
    let events = Arc::new(FakeAlertEvents::default());
    let rules = Arc::new(FakeAlertRules {
        rules: Mutex::new(Vec::new()),
        next_id: Mutex::new(0),
        events: events.clone(),
    });
    rules
        .add(&NewAlertRule {
            target: target.clone(),
            item: item(1),
            condition: AlertCondition::PriceBelow { copper: 150 },
            note: None,
        })
        .expect("add rule");

    let snapshots = Arc::new(FakeSnapshots::new());
    // One stale feed: the newest snapshot is ~2.3 days old, past the 48h gate.
    snapshots
        .record(
            &NewSnapshot {
                target: target.clone(),
                kind: PayloadKind::Commodities,
                fetched_at: today - 200_000,
                source_last_modified: None,
                entry_count: 1,
                dropped_count: 0,
                dropped_reasons: std::collections::BTreeMap::default(),
                status: SnapshotStatus::Ok,
            },
            &[],
            b"".as_slice(),
        )
        .expect("record stale snapshot");

    let clock = MutableClock::new(today);
    let sales = Arc::new(FakeSales::default());
    let service = AlertEvaluationService::new(
        rules.clone(),
        events.clone(),
        Arc::new(amtracker_core::services::metrics::MetricsService::new(
            history.clone(),
            Arc::new(FakeCache::default()),
            sales.clone(),
            clock.clone(),
        )),
        sales,
        snapshots,
        history,
        None,
        clock.clone(),
        48 * 60 * 60,
        1,
    );

    // The rule would fire on its block (the fixture fold is 100 ≤ 150), but
    // the stale gate must refuse — and count the skip.
    let run = service.evaluate(&target, 21_600).expect("evaluate");
    assert_eq!(run.evaluated, 1);
    assert_eq!(run.fired, 0);
    assert_eq!(run.skipped_stale, 1);
    let recent = events.recent(&target, 10).expect("recent");
    assert_eq!(recent.as_slice(), &[], "stale gate must not record events");
}

/// Seeds a `PriceBelow` rule plus its Commodity-category fold so the rule
/// would fire without the freshness gate.
fn price_below_fixture(
    target: &TargetId,
    today: i64,
) -> (Arc<FakeHistory>, Arc<FakeAlertRules>, Arc<FakeAlertEvents>) {
    use amtracker_core::domain::{
        AlertCondition,
        NewAlertRule,
    };

    let history = Arc::new(FakeHistory::default());
    let item1 = item(1);
    let mut fold = DayFold::new(item1.clone());
    fold.apply(&[listing(1, &item1, 100, 1)]);
    history
        .save_fold(
            target,
            &item1,
            amtracker_core::domain::utc_day(today),
            Category::Commodity,
            &fold,
        )
        .expect("save fold");
    let events = Arc::new(FakeAlertEvents::default());
    let rules = Arc::new(FakeAlertRules {
        rules: Mutex::new(Vec::new()),
        next_id: Mutex::new(0),
        events: events.clone(),
    });
    rules
        .add(&NewAlertRule {
            target: target.clone(),
            item: item1,
            condition: AlertCondition::PriceBelow { copper: 150 },
            note: None,
        })
        .expect("add rule");
    (history, rules, events)
}

#[test]
fn freshness_gate_lets_exact_age_pass_and_blocks_beyond_it() {
    use amtracker_core::{
        domain::NewSnapshot,
        ports::AlertEventRepository,
        services::alert::AlertEvaluationService,
    };

    let today = 1_000_000;
    let target = TargetId("us-4".into());
    let gate = 48 * 60 * 60;
    let (history, rules, events) = price_below_fixture(&target, today);

    let snapshots = Arc::new(FakeSnapshots::new());
    // Age exactly == gate: fresh enough (the gate compares strictly older).
    snapshots
        .record(
            &NewSnapshot {
                target: target.clone(),
                kind: PayloadKind::Commodities,
                fetched_at: today - gate,
                source_last_modified: None,
                entry_count: 1,
                dropped_count: 0,
                dropped_reasons: std::collections::BTreeMap::default(),
                status: SnapshotStatus::Ok,
            },
            &[],
            b"".as_slice(),
        )
        .expect("record boundary snapshot");

    let clock = MutableClock::new(today);
    let sales = Arc::new(FakeSales::default());
    let service = AlertEvaluationService::new(
        rules.clone(),
        events.clone(),
        Arc::new(amtracker_core::services::metrics::MetricsService::new(
            history.clone(),
            Arc::new(FakeCache::default()),
            sales.clone(),
            clock.clone(),
        )),
        sales,
        snapshots,
        history,
        None,
        clock.clone(),
        gate,
        1,
    );

    let run = service.evaluate(&target, 0).expect("evaluate at the boundary");
    assert_eq!(run.fired, 1, "age == gate still fires");
    assert_eq!(run.skipped_stale, 0);

    // One second older: age > gate now, so the very same rule skips (cooldown
    // disabled to isolate the gate).
    clock.advance(1);
    let run = service.evaluate(&target, 0).expect("evaluate past the boundary");
    assert_eq!(run.evaluated, 1);
    assert_eq!(run.fired, 0);
    assert_eq!(run.skipped_stale, 1);
    let recent = events.recent(&target, 10).expect("recent");
    assert_eq!(recent.len(), 1, "only the boundary pass recorded an event");
}

#[test]
fn freshness_gate_ages_from_source_last_modified() {
    use amtracker_core::{
        domain::NewSnapshot,
        services::alert::AlertEvaluationService,
    };

    let today = 1_000_000;
    let target = TargetId("us-4".into());
    let (history, rules, events) = price_below_fixture(&target, today);

    let snapshots = Arc::new(FakeSnapshots::new());
    // The fetch stamp alone would read as ~4.6 days stale, but the source's
    // Last-Modified is fresh — the gate must anchor on the data's own stamp.
    snapshots
        .record(
            &NewSnapshot {
                target: target.clone(),
                kind: PayloadKind::Commodities,
                fetched_at: today - 400_000,
                source_last_modified: Some(today - 60),
                entry_count: 1,
                dropped_count: 0,
                dropped_reasons: std::collections::BTreeMap::default(),
                status: SnapshotStatus::Ok,
            },
            &[],
            b"".as_slice(),
        )
        .expect("record snapshot");

    let clock = MutableClock::new(today);
    let sales = Arc::new(FakeSales::default());
    let service = AlertEvaluationService::new(
        rules.clone(),
        events.clone(),
        Arc::new(amtracker_core::services::metrics::MetricsService::new(
            history.clone(),
            Arc::new(FakeCache::default()),
            sales.clone(),
            clock.clone(),
        )),
        sales,
        snapshots,
        history,
        None,
        clock.clone(),
        48 * 60 * 60,
        1,
    );

    let run = service.evaluate(&target, 0).expect("evaluate");
    assert_eq!(run.fired, 1, "last-modified anchored age is fresh");
    assert_eq!(run.skipped_stale, 0);
}

#[test]
fn no_snapshots_read_as_not_stale() {
    use amtracker_core::services::alert::AlertEvaluationService;

    let today = 1_000_000;
    let target = TargetId("us-4".into());
    let gate = 48 * 60 * 60;
    let (history, rules, events) = price_below_fixture(&target, today);
    let snapshots = Arc::new(FakeSnapshots::new());

    let clock = MutableClock::new(today);
    let sales = Arc::new(FakeSales::default());
    let service = AlertEvaluationService::new(
        rules.clone(),
        events.clone(),
        Arc::new(amtracker_core::services::metrics::MetricsService::new(
            history.clone(),
            Arc::new(FakeCache::default()),
            sales.clone(),
            clock.clone(),
        )),
        sales,
        snapshots,
        history,
        None,
        clock.clone(),
        gate,
        1,
    );

    let run = service.evaluate(&target, 0).expect("evaluate");
    assert_eq!(run.fired, 1, "no snapshots = no data yet, not stale");
    assert_eq!(run.skipped_stale, 0);
}

#[test]
fn freshness_gate_is_per_market_kind() {
    use amtracker_core::{
        domain::{
            AlertCondition,
            Category,
            NewAlertRule,
            NewSnapshot,
        },
        services::alert::AlertEvaluationService,
    };

    let today = 1_000_000;
    let target = TargetId("us-4".into());
    let commodity_item = item(7);
    let auction_item = item(8);

    // Fresh commodity evidence for item 7; fresh-per-fold auctions evidence
    // for item 8 (only its market's feed will be stale).
    let history = Arc::new(FakeHistory::default());
    let mut commodity_fold = DayFold::new(commodity_item.clone());
    commodity_fold.apply(&[listing(1, &commodity_item, 100, 1)]);
    history
        .save_fold(
            &target,
            &commodity_item,
            amtracker_core::domain::utc_day(today),
            Category::Commodity,
            &commodity_fold,
        )
        .expect("save commodity fold");
    let mut auction_fold = DayFold::new(auction_item.clone());
    auction_fold.apply(&[listing(2, &auction_item, 100, 1)]);
    history
        .save_fold(
            &target,
            &auction_item,
            amtracker_core::domain::utc_day(today),
            Category::Item,
            &auction_fold,
        )
        .expect("save item fold");

    let events = Arc::new(FakeAlertEvents::default());
    let rules = Arc::new(FakeAlertRules {
        rules: Mutex::new(Vec::new()),
        next_id: Mutex::new(0),
        events: events.clone(),
    });
    for item_ref in [&commodity_item, &auction_item] {
        rules
            .add(&NewAlertRule {
                target: target.clone(),
                item: item_ref.clone(),
                condition: AlertCondition::PriceBelow { copper: 150 },
                note: None,
            })
            .expect("add rule");
    }

    let snapshots = Arc::new(FakeSnapshots::new());
    let snap = |kind, fetched_at| NewSnapshot {
        target: target.clone(),
        kind,
        fetched_at,
        source_last_modified: None,
        entry_count: 1,
        dropped_count: 0,
        dropped_reasons: std::collections::BTreeMap::default(),
        status: SnapshotStatus::Ok,
    };
    // Commodities fresh (now); auctions stale (~2.3 days). The old
    // newest-of-both gate would have armed BOTH rules on the fresh feed.
    snapshots
        .record(&snap(PayloadKind::Commodities, today), &[], b"".as_slice())
        .expect("record fresh commodities snapshot");
    snapshots
        .record(&snap(PayloadKind::Auctions, today - 200_000), &[], b"".as_slice())
        .expect("record stale auctions snapshot");

    let clock = MutableClock::new(today);
    let sales = Arc::new(FakeSales::default());
    let service = AlertEvaluationService::new(
        rules.clone(),
        events.clone(),
        Arc::new(amtracker_core::services::metrics::MetricsService::new(
            history.clone(),
            Arc::new(FakeCache::default()),
            sales.clone(),
            clock.clone(),
        )),
        sales,
        snapshots,
        history,
        None,
        clock.clone(),
        48 * 60 * 60,
        1,
    );

    let run = service.evaluate(&target, 0).expect("evaluate");
    assert_eq!(run.evaluated, 2);
    assert_eq!(run.fired, 1, "the commodity rule fires on its own fresh feed");
    assert_eq!(
        run.skipped_stale, 1,
        "the auctions rule cannot fire on the sibling feed's freshness"
    );
    let stored = events.recent(&target, 10).expect("recent");
    assert_eq!(stored.len(), 1);
    assert!(stored[0].message.contains("[commodity]"), "{}", stored[0].message);
}

/// Live-deal fixture for the floor/new-listing conditions: item 1 holds a
/// 7-day value of 1 000 (two days of 30 single-unit listings), and the newest
/// snapshot lists it at 450 (already seen an hour earlier), 400 and 200 × 5
/// (both new to it).
fn live_deal_fixture(
    condition: amtracker_core::domain::AlertCondition,
    min_samples: u32,
) -> (TargetId, amtracker_core::services::alert::AlertEvaluationService, Arc<FakeAlertEvents>) {
    use amtracker_core::{
        domain::NewAlertRule,
        services::alert::AlertEvaluationService,
    };

    let now = 1_000_000;
    let today = utc_day(now);
    let target = TargetId("us-4".into());
    let item1 = item(1);
    let history = Arc::new(FakeHistory::default());
    *history.item_rows.lock().unwrap() =
        vec![day_row(1, today - 1, 30, 900, 1_000), day_row(1, today, 30, 900, 1_000)];

    let snapshots = Arc::new(FakeSnapshots::new());
    let snap = |fetched_at: i64| NewSnapshot {
        target: target.clone(),
        kind: PayloadKind::Commodities,
        fetched_at,
        source_last_modified: None,
        entry_count: 3,
        dropped_count: 0,
        dropped_reasons: BTreeMap::new(),
        status: SnapshotStatus::Ok,
    };
    snapshots
        .record(&snap(now - 3_600), &[listing(1, &item1, 450, 1)], b"".as_slice())
        .expect("record the earlier snapshot");
    snapshots
        .record(
            &snap(now),
            &[listing(1, &item1, 450, 1), listing(2, &item1, 200, 5), listing(3, &item1, 400, 1)],
            b"".as_slice(),
        )
        .expect("record the newest snapshot");

    let events = Arc::new(FakeAlertEvents::default());
    let rules = Arc::new(FakeAlertRules {
        rules: Mutex::new(Vec::new()),
        next_id: Mutex::new(0),
        events: events.clone(),
    });
    rules
        .add(&NewAlertRule { target: target.clone(), item: item1, condition, note: None })
        .expect("add rule");

    let clock = MutableClock::new(now);
    let sales = Arc::new(FakeSales::default());
    let service = AlertEvaluationService::new(
        rules.clone(),
        events.clone(),
        Arc::new(amtracker_core::services::metrics::MetricsService::new(
            history.clone(),
            Arc::new(FakeCache::default()),
            sales.clone(),
            clock.clone(),
        )),
        sales,
        snapshots,
        history,
        None,
        clock,
        0,
        min_samples,
    );
    (target, service, events)
}

/// `floor-below` watches the newest snapshot's floor — what a buyer can
/// actually buy — not the day's median.
#[test]
fn floor_below_fires_on_the_live_floor() {
    use amtracker_core::domain::AlertCondition;

    let (target, service, events) =
        live_deal_fixture(AlertCondition::FloorBelow { copper: 450 }, 30);
    let run = service.evaluate(&target, 0).expect("evaluate");
    assert_eq!(run.fired, 1);
    let stored = events.recent(&target, 10).expect("recent");
    assert_eq!(stored[0].observed, Some(200.0));
    assert!(
        stored[0].message.contains("live floor 200 copper (target ≤ 450)"),
        "{}",
        stored[0].message
    );

    let (target, service, events) =
        live_deal_fixture(AlertCondition::FloorBelow { copper: 199 }, 30);
    assert_eq!(service.evaluate(&target, 0).expect("evaluate").fired, 0);
    assert_eq!(
        events.recent(&target, 10).expect("recent"),
        Vec::new(),
        "a floor above the threshold records nothing"
    );
}

/// `floor-below-value` compares the live floor with the ranking's discount
/// reference, and only with the configured evidence behind that value.
#[test]
fn floor_below_value_reads_the_quantity_weighted_value() {
    use amtracker_core::domain::AlertCondition;

    let (target, service, events) =
        live_deal_fixture(AlertCondition::FloorBelowValue { fraction: 0.5 }, 30);
    let run = service.evaluate(&target, 0).expect("evaluate");
    assert_eq!(run.fired, 1, "200 is half of the 1 000 value");
    let stored = events.recent(&target, 10).expect("recent");
    assert!(stored[0].message.contains("≤ 50% of 7-day value 1000"), "{}", stored[0].message);

    let (target, service, _events) =
        live_deal_fixture(AlertCondition::FloorBelowValue { fraction: 0.15 }, 30);
    assert_eq!(
        service.evaluate(&target, 0).expect("evaluate").fired,
        0,
        "200 is not within 15% of 1 000"
    );

    let (target, service, _events) =
        live_deal_fixture(AlertCondition::FloorBelowValue { fraction: 0.5 }, 100);
    assert_eq!(
        service.evaluate(&target, 0).expect("evaluate").fired,
        0,
        "60 listings of evidence cannot back a 100-listing floor"
    );
}

/// `new-listing-below` counts only listings first sighted in the newest
/// snapshot, and never re-counts one the rule already fired for.
#[test]
fn new_listing_below_counts_only_fresh_listings_once() {
    use amtracker_core::domain::AlertCondition;

    let (target, service, events) =
        live_deal_fixture(AlertCondition::NewListingBelow { fraction: 0.5 }, 30);
    let run = service.evaluate(&target, 0).expect("evaluate");
    assert_eq!(run.fired, 1);
    let stored = events.recent(&target, 10).expect("recent");
    assert_eq!(stored[0].observed, Some(200.0), "the cheapest fresh listing");
    let message = &stored[0].message;
    assert!(message.contains("2 new listing(s) from 200 copper"), "{message}");
    assert!(message.contains("6 units"), "5 + 1 units of the two fresh listings: {message}");

    // Same snapshot again, cooldown disabled: the listings are no longer new
    // since the firing, so nothing re-fires.
    assert_eq!(service.evaluate(&target, 0).expect("evaluate again").fired, 0);

    let (target, service, _events) =
        live_deal_fixture(AlertCondition::NewListingBelow { fraction: 0.3 }, 30);
    let run = service.evaluate(&target, 0).expect("evaluate");
    assert_eq!(run.fired, 1, "only the 200 listing sits within 30% of the value");

    let (target, service, _events) =
        live_deal_fixture(AlertCondition::NewListingBelow { fraction: 0.19 }, 30);
    assert_eq!(
        service.evaluate(&target, 0).expect("evaluate").fired,
        0,
        "nothing fresh is that cheap"
    );
}

/// The 450 listing was already up an hour ago: a new-listing rule must not
/// count it, however cheap it is.
#[test]
fn new_listing_below_ignores_listings_already_up() {
    use amtracker_core::domain::AlertCondition;

    let now = 1_000_000;
    let today = utc_day(now);
    let target = TargetId("us-4".into());
    let item1 = item(1);
    let history = Arc::new(FakeHistory::default());
    *history.item_rows.lock().unwrap() =
        vec![day_row(1, today - 1, 30, 900, 1_000), day_row(1, today, 30, 900, 1_000)];
    let snapshots = Arc::new(FakeSnapshots::new());
    let snap =
        |fetched_at: i64, listings: &[amtracker_core::domain::NormalizedListing]| NewSnapshot {
            target: target.clone(),
            kind: PayloadKind::Commodities,
            fetched_at,
            source_last_modified: None,
            entry_count: u64::try_from(listings.len()).unwrap_or(u64::MAX),
            dropped_count: 0,
            dropped_reasons: BTreeMap::new(),
            status: SnapshotStatus::Ok,
        };
    // A 100-copper listing was up an hour ago and still is: not news.
    let earlier = [listing(1, &item1, 100, 1), listing(2, &item1, 900, 1)];
    let newest = earlier.clone();
    snapshots
        .record(&snap(now - 3_600, &earlier), &earlier, b"".as_slice())
        .expect("record the earlier snapshot");
    snapshots
        .record(&snap(now, &newest), &newest, b"".as_slice())
        .expect("record the newest snapshot");
    let events = Arc::new(FakeAlertEvents::default());
    let rules = Arc::new(FakeAlertRules {
        rules: Mutex::new(Vec::new()),
        next_id: Mutex::new(0),
        events: events.clone(),
    });
    rules
        .add(&amtracker_core::domain::NewAlertRule {
            target: target.clone(),
            item: item1,
            condition: AlertCondition::NewListingBelow { fraction: 0.5 },
            note: None,
        })
        .expect("add rule");
    let clock = MutableClock::new(now);
    let sales = Arc::new(FakeSales::default());
    let service = amtracker_core::services::alert::AlertEvaluationService::new(
        rules.clone(),
        events.clone(),
        Arc::new(amtracker_core::services::metrics::MetricsService::new(
            history.clone(),
            Arc::new(FakeCache::default()),
            sales.clone(),
            clock.clone(),
        )),
        sales,
        snapshots,
        history,
        None,
        clock,
        0,
        30,
    );

    let run = service.evaluate(&target, 0).expect("evaluate");
    assert_eq!(run.fired, 0, "a listing that stayed up is not a new listing");
}

#[test]
fn merged_pet_blocks_pool_the_newest_variant_sale() {
    use amtracker_core::{
        domain::{
            Category,
            SaleRecency,
            Span,
        },
        services::metrics::MetricsService,
    };

    let today = 1_000_000;
    let target = TargetId("us-4".into());
    let variant_a =
        amtracker_core::domain::ItemRef::Pet { species: 2546, level: 1, quality: 3, breed: 4 };
    let variant_b =
        amtracker_core::domain::ItemRef::Pet { species: 2546, level: 1, quality: 3, breed: 11 };

    let history = Arc::new(FakeHistory::default());
    for (auction_id, variant) in [(10, &variant_a), (11, &variant_b)] {
        let mut fold = DayFold::new(variant.clone());
        fold.apply(&[listing(auction_id, variant, 900_000, 1)]);
        history
            .save_fold(
                &target,
                variant,
                amtracker_core::domain::utc_day(today),
                Category::Pet,
                &fold,
            )
            .expect("save variant fold");
    }
    let sales = Arc::new(FakeSales::default());
    sales.recencies.lock().unwrap().insert(
        variant_a.clone(),
        SaleRecency {
            last_sale_day: amtracker_core::domain::utc_day(today) - 30,
            closures_since: 5,
        },
    );
    sales.recencies.lock().unwrap().insert(
        variant_b.clone(),
        SaleRecency {
            last_sale_day: amtracker_core::domain::utc_day(today) - 2,
            closures_since: 3,
        },
    );

    let clock = Arc::new(FixedClock(today));
    let metrics =
        MetricsService::new(history, Arc::new(FakeCache::default()), sales.clone(), clock);
    let block = metrics
        .block_merged(&target, &[variant_a.clone(), variant_b.clone()], Category::Pet, Span::D1)
        .expect("merged block")
        .expect("block from seeded folds");
    assert_eq!(
        block.days_since_last_sale,
        Some(2),
        "MAX pooling: the newest variant's sale anchors the species"
    );
    // The port-default pool sums the per-member readings (5 + 3); the exact
    // pooled closure sum is the store's query (see the infra test).
    assert_eq!(block.closures_since_last_sale, Some(8));
}

#[derive(Default)]
struct FakeAlertRules {
    rules: Mutex<Vec<amtracker_core::domain::AlertRule>>,
    next_id: Mutex<i64>,
    events: Arc<FakeAlertEvents>,
}

impl AlertRuleRepository for FakeAlertRules {
    fn add(
        &self,
        rule: &amtracker_core::domain::NewAlertRule,
    ) -> Result<amtracker_core::domain::AlertRule, StoreError> {
        let mut next = self.next_id.lock().unwrap();
        *next += 1;
        let id = *next;
        let stored = amtracker_core::domain::AlertRule {
            id,
            target: rule.target.clone(),
            item: rule.item.clone(),
            condition: rule.condition,
            note: rule.note.clone(),
            created_at: 1,
            last_fired_at: None,
        };
        self.rules.lock().unwrap().push(stored.clone());
        Ok(stored)
    }

    fn remove(&self, rule_id: i64) -> Result<bool, StoreError> {
        let mut rules = self.rules.lock().unwrap();
        let before = rules.len();
        rules.retain(|rule| rule.id != rule_id);
        Ok(rules.len() != before)
    }

    fn list(
        &self,
        target: &TargetId,
    ) -> Result<Vec<amtracker_core::domain::AlertRule>, StoreError> {
        Ok(self
            .rules
            .lock()
            .unwrap()
            .iter()
            .filter(|rule| rule.target == *target)
            .cloned()
            .collect())
    }

    fn record_firing(
        &self,
        event: &amtracker_core::domain::NewAlertEvent,
    ) -> Result<i64, StoreError> {
        let event_id = self.events.record(event);
        for rule in self.rules.lock().unwrap().iter_mut() {
            if rule.id == event.rule_id {
                rule.last_fired_at = Some(event.fired_at);
            }
        }
        Ok(event_id)
    }
}

#[derive(Default)]
struct FakeAlertEvents {
    events: Mutex<Vec<amtracker_core::domain::AlertEvent>>,
}

impl FakeAlertEvents {
    fn record(&self, event: &amtracker_core::domain::NewAlertEvent) -> i64 {
        let mut events = self.events.lock().unwrap();
        let id = i64::try_from(events.len() + 1).unwrap_or(i64::MAX);
        events.push(amtracker_core::domain::AlertEvent {
            id,
            rule_id: event.rule_id,
            target: event.target.clone(),
            item: event.item.clone(),
            condition: event.condition,
            observed: event.observed,
            message: event.message.clone(),
            fired_at: event.fired_at,
        });
        id
    }
}

impl AlertEventRepository for FakeAlertEvents {
    fn recent(
        &self,
        target: &TargetId,
        limit: usize,
    ) -> Result<Vec<amtracker_core::domain::AlertEvent>, StoreError> {
        let events = self.events.lock().unwrap();
        Ok(events
            .iter()
            .filter(|event| event.target == *target)
            .rev()
            .take(limit)
            .cloned()
            .collect())
    }
}

/// Dispatcher that records deliveries — for asserting dispatch counts.
struct RecordingDispatcher(Mutex<usize>);

impl amtracker_core::ports::AlertDispatchPort for RecordingDispatcher {
    fn dispatch(
        &self,
        _event: &amtracker_core::domain::AlertEvent,
    ) -> Result<(), amtracker_core::error::AlertDispatchError> {
        *self.0.lock().unwrap() += 1;
        Ok(())
    }
}

/// Dispatcher that always fails — for asserting failure isolation.
struct FailingDispatcher;

impl amtracker_core::ports::AlertDispatchPort for FailingDispatcher {
    fn dispatch(
        &self,
        _event: &amtracker_core::domain::AlertEvent,
    ) -> Result<(), amtracker_core::error::AlertDispatchError> {
        Err(amtracker_core::error::AlertDispatchError::Status(500))
    }
}

// --------------------------------------------------------- opportunity scans

/// Clock the tests can move forward to simulate TTL expiry and debounce
/// windows.
struct MutableClock(Mutex<i64>);

impl MutableClock {
    fn new(now: i64) -> Arc<Self> {
        Arc::new(Self(Mutex::new(now)))
    }

    fn advance(&self, secs: i64) {
        *self.0.lock().unwrap() += secs;
    }
}

impl ClockPort for MutableClock {
    fn now(&self) -> i64 {
        *self.0.lock().unwrap()
    }
}

/// Full-market history fake: scripted day rows plus a read counter, so tests
/// can prove that steady-state requests touch no store; optional daily lows
/// served by `daily_lows` (default: none, like a fresh hour fold).
struct CountingHistory {
    rows: Vec<ItemDayRow>,
    item_day_rows_calls: Mutex<usize>,
    lows: Mutex<Vec<amtracker_core::domain::ItemDayLow>>,
    daily_lows_calls: Mutex<usize>,
}

impl CountingHistory {
    fn new(rows: Vec<ItemDayRow>) -> Self {
        Self {
            rows,
            item_day_rows_calls: Mutex::new(0),
            lows: Mutex::new(Vec::new()),
            daily_lows_calls: Mutex::new(0),
        }
    }

    fn item_day_rows_calls(&self) -> usize {
        *self.item_day_rows_calls.lock().unwrap()
    }

    fn daily_lows_calls(&self) -> usize {
        *self.daily_lows_calls.lock().unwrap()
    }

    /// Scripts `days` daily lows for an item, ending `days` before today.
    fn set_lows(&self, item_id: i64, today: i64, days: &[i64]) {
        *self.lows.lock().unwrap() = days
            .iter()
            .enumerate()
            .map(|(index, min)| amtracker_core::domain::ItemDayLow {
                item: item(item_id),
                day: today - 1 - i64::try_from(index).unwrap_or(i64::MAX),
                min: *min,
            })
            .collect();
    }

    /// Scripts one more daily low row for an item on any day, today included,
    /// handed over after whatever `set_lows` scripted.
    fn add_low(&self, item_id: i64, day: i64, min: i64) {
        self.lows.lock().unwrap().push(amtracker_core::domain::ItemDayLow {
            item: item(item_id),
            day,
            min,
        });
    }
}

impl PriceHistoryRepository for CountingHistory {
    fn load_fold(
        &self,
        _target: &TargetId,
        _item: &ItemRef,
        _day: i64,
        _category: amtracker_core::domain::Category,
    ) -> Result<Option<DayFold>, StoreError> {
        Ok(None)
    }

    fn save_fold(
        &self,
        _target: &TargetId,
        _item: &ItemRef,
        _day: i64,
        _category: amtracker_core::domain::Category,
        _fold: &DayFold,
    ) -> Result<(), StoreError> {
        Ok(())
    }

    fn prune_raw_before(&self, _target: &TargetId, _day: i64) -> Result<u64, StoreError> {
        Ok(0)
    }

    fn items_with_data(
        &self,
        _target: &TargetId,
        _since_day: i64,
        _category: amtracker_core::domain::Category,
    ) -> Result<Vec<ItemRef>, StoreError> {
        Ok(Vec::new())
    }

    fn item_day_rows(
        &self,
        _target: &TargetId,
        _since_day: i64,
        _category: amtracker_core::domain::Category,
    ) -> Result<Vec<ItemDayRow>, StoreError> {
        *self.item_day_rows_calls.lock().unwrap() += 1;
        Ok(self.rows.clone())
    }

    fn item_day_rows_for_item(
        &self,
        _target: &TargetId,
        _item: &ItemRef,
        _since_day: i64,
        _category: amtracker_core::domain::Category,
    ) -> Result<Vec<ItemDayRow>, StoreError> {
        Ok(Vec::new())
    }

    fn daily_lows(
        &self,
        _target: &TargetId,
        _kind: PayloadKind,
        _since_day: i64,
    ) -> Result<Vec<amtracker_core::domain::ItemDayLow>, StoreError> {
        *self.daily_lows_calls.lock().unwrap() += 1;
        Ok(self.lows.lock().unwrap().clone())
    }
}

/// Catalog fake for the vendor-price lookups: a scripted id → sell price map,
/// nothing else (the ranking never touches the rest of the catalog).
#[derive(Default)]
struct FakeCatalog {
    sell_prices: Mutex<HashMap<i64, i64>>,
}

impl amtracker_core::ports::ItemCatalogRepository for FakeCatalog {
    fn upsert(
        &self,
        _flavor: &amtracker_core::domain::Flavor,
        _records: &[amtracker_core::domain::NameRecord],
    ) -> Result<(), StoreError> {
        Ok(())
    }

    fn upsert_pets(
        &self,
        _flavor: &amtracker_core::domain::Flavor,
        _records: &[amtracker_core::domain::PetNameRecord],
    ) -> Result<(), StoreError> {
        Ok(())
    }

    fn search(
        &self,
        _query: &str,
        _limit: usize,
        _offset: usize,
    ) -> Result<Vec<amtracker_core::domain::SearchHit>, StoreError> {
        Ok(Vec::new())
    }

    fn by_id(
        &self,
        _flavor: &amtracker_core::domain::Flavor,
        _item_id: i64,
    ) -> Result<Option<amtracker_core::domain::NameRecord>, StoreError> {
        Ok(None)
    }

    fn pet_by_species(
        &self,
        _flavor: &amtracker_core::domain::Flavor,
        _species_id: i64,
    ) -> Result<Option<amtracker_core::domain::PetNameRecord>, StoreError> {
        Ok(None)
    }

    fn browse(
        &self,
        _after: Option<&amtracker_core::domain::BrowseCursor>,
        _limit: usize,
    ) -> Result<(Vec<amtracker_core::domain::SearchHit>, bool), StoreError> {
        Ok((Vec::new(), false))
    }

    fn counts(&self) -> Result<amtracker_core::domain::CatalogCounts, StoreError> {
        Ok(amtracker_core::domain::CatalogCounts { items: 0, pets: 0 })
    }

    fn sell_prices(
        &self,
        _flavor: &amtracker_core::domain::Flavor,
        item_ids: &[i64],
    ) -> Result<HashMap<i64, i64>, StoreError> {
        let prices = self.sell_prices.lock().unwrap();
        Ok(item_ids.iter().filter_map(|id| prices.get(id).map(|price| (*id, *price))).collect())
    }
}

/// Sales fake: a deterministic per-item ledger (item 1: one sale, three
/// expiries — a 0.25 rate), a batch-call counter, and an injectable failure
/// mode for the failed-refresh resilience test.
#[derive(Default)]
struct CountingSales {
    sale_counts_each_calls: Mutex<usize>,
    fail_sale_counts_each: Mutex<bool>,
    /// Optional per-item sold-price histograms served by `sold_price_each`
    /// (default: none, like a ledger that predates sold prices).
    sold: Mutex<HashMap<ItemRef, Vec<(i64, i64)>>>,
    /// Optional per-item units sold served by `qty_sold`/`qty_sold_each`
    /// (default: none — no ledger rows).
    units: Mutex<HashMap<ItemRef, i64>>,
}

impl CountingSales {
    fn sale_counts_each_calls(&self) -> usize {
        *self.sale_counts_each_calls.lock().unwrap()
    }

    fn set_sale_counts_each_failure(&self, fail: bool) {
        *self.fail_sale_counts_each.lock().unwrap() = fail;
    }

    fn set_units(&self, units: &[(i64, i64)]) {
        *self.units.lock().unwrap() = units.iter().map(|(id, units)| (item(*id), *units)).collect();
    }
}

impl SalesRepository for CountingSales {
    fn observe(
        &self,
        _target: &TargetId,
        _kind: PayloadKind,
        _listings: &[amtracker_core::domain::NormalizedListing],
        _snapshot_id: i64,
        _at: i64,
    ) -> Result<(), StoreError> {
        Ok(())
    }

    fn close_missing(
        &self,
        _target: &TargetId,
        _kind: PayloadKind,
        _snapshot_id: i64,
        _at: i64,
    ) -> Result<Vec<amtracker_core::domain::SaleCredit>, StoreError> {
        Ok(Vec::new())
    }

    fn sale_rate(
        &self,
        _target: &TargetId,
        _item: &ItemRef,
        _days: i64,
        _category: amtracker_core::domain::Category,
    ) -> Result<Option<f64>, StoreError> {
        Ok(None)
    }

    fn sale_counts_each(
        &self,
        _target: &TargetId,
        items: &[ItemRef],
        _days: i64,
        _category: amtracker_core::domain::Category,
    ) -> Result<Vec<Option<amtracker_core::domain::SaleCounts>>, StoreError> {
        *self.sale_counts_each_calls.lock().unwrap() += 1;
        if *self.fail_sale_counts_each.lock().unwrap() {
            return Err(StoreError::Backend("sales store unavailable".into()));
        }
        Ok(items
            .iter()
            .map(|i| {
                (*i == item(1))
                    .then_some(amtracker_core::domain::SaleCounts { sold: 1, expired: 3 })
            })
            .collect())
    }

    fn sold_price_each(
        &self,
        _target: &TargetId,
        items: &[ItemRef],
        _days: i64,
        _category: amtracker_core::domain::Category,
    ) -> Result<Vec<Vec<(i64, i64)>>, StoreError> {
        let sold = self.sold.lock().unwrap();
        Ok(items.iter().map(|item| sold.get(item).cloned().unwrap_or_default()).collect())
    }

    fn qty_sold(
        &self,
        _target: &TargetId,
        item: &ItemRef,
        _days: i64,
        _category: amtracker_core::domain::Category,
    ) -> Result<Option<i64>, StoreError> {
        Ok(self.units.lock().unwrap().get(item).copied())
    }
}

/// Minimal-but-valid tracker config for the opportunity service specs.
fn opportunity_config() -> TrackerConfig {
    TrackerConfig {
        server: amtracker_core::config::ServerConfig {
            bind: "127.0.0.1:0".into(),
            token_env: None,
            allow_open: true,
            feed_publish_secs: 300,
        },
        storage: amtracker_core::config::StorageConfig {
            database: "mem.sqlite3".into(),
            raw_listing_days: 7,
            sight_retention_days: 0,
            item_hour_retention_days: 45,
            archive_dir: "raw".into(),
            feed_dir: "feeds".into(),
            backup_dir: None,
            backup_secs: 0,
            backup_keep: 7,
            vacuum: amtracker_core::config::VacuumPolicy::Off,
        },
        metrics: amtracker_core::config::MetricsConfig {
            spans: vec![amtracker_core::domain::Span::D1],
        },
        opportunities: amtracker_core::config::OpportunitiesConfig {
            min_samples: 1,
            weights: amtracker_core::config::ScoreWeights {
                discount: 0.4,
                sale: 0.3,
                churn: 0.2,
                stability: 0.1,
            },
        },
        alerts: amtracker_core::config::AlertsConfig {
            enabled: false,
            cooldown_secs: 21_600,
            delivery: "log".into(),
            webhook_env: None,
            token_env: None,
            chat_id_env: None,
            max_data_age_secs: 0,
        },
        crafts: amtracker_core::config::CraftsConfig::default(),
        catalog: amtracker_core::config::CatalogConfig::default(),
        export: amtracker_core::config::ExportConfig::default(),
        targets: vec![target()],
    }
}

fn day_row(item_id: i64, day: i64, listing_count: u64, min: i64, median: i64) -> ItemDayRow {
    ItemDayRow {
        item: item(item_id),
        category: Category::Commodity,
        day,
        listing_count,
        qty_sum: 0,
        min,
        min_qty: 1,
        p05: min,
        median,
        qty_median: median,
        mad: 500,
    }
}

/// Two ranked items: item 1 with a steep discount and sales evidence, item 2
/// with a modest discount and none.
fn scan_day_rows() -> Vec<ItemDayRow> {
    let today = amtracker_core::domain::utc_day(1_000_000);
    vec![
        day_row(1, today - 1, 900, 45_000, 90_000),
        day_row(1, today, 1_100, 55_000, 110_000),
        day_row(2, today, 300, 80_000, 95_000),
    ]
}

/// What the newest snapshot lists for the shared fixture: item 1 at its day
/// floor (ten single-unit listings), item 2 a little under its median — both
/// live, both rankable.
fn live_listings() -> Vec<amtracker_core::domain::NormalizedListing> {
    (0..10)
        .map(|n| listing(5_000 + n, &item(1), 55_000, 1))
        .chain((0..5).map(|n| listing(6_000 + n, &item(2), 90_000, 1)))
        .collect()
}

/// A fresh opportunity service over the shared fixture: scripted rows, the
/// live snapshot above, counting sales fake, movable clock.
fn opportunity_fixture(
    now: i64,
) -> (Arc<OpportunityService>, Arc<CountingHistory>, Arc<CountingSales>, Arc<MutableClock>) {
    opportunity_fixture_with(now, scan_day_rows(), &live_listings())
}

/// The fixture with caller-scripted day rows and newest-snapshot listings.
fn opportunity_fixture_with(
    now: i64,
    rows: Vec<ItemDayRow>,
    live: &[amtracker_core::domain::NormalizedListing],
) -> (Arc<OpportunityService>, Arc<CountingHistory>, Arc<CountingSales>, Arc<MutableClock>) {
    opportunity_fixture_at(now, rows, live, 1)
}

/// The fixture with an explicit evidence floor (`[opportunities].min_samples`).
fn opportunity_fixture_at(
    now: i64,
    rows: Vec<ItemDayRow>,
    live: &[amtracker_core::domain::NormalizedListing],
    min_samples: u32,
) -> (Arc<OpportunityService>, Arc<CountingHistory>, Arc<CountingSales>, Arc<MutableClock>) {
    opportunity_fixture_all(now, rows, live, min_samples, Arc::new(FakeCatalog::default()))
}

/// The fixture with an explicit evidence floor and catalog (vendor prices).
fn opportunity_fixture_all(
    now: i64,
    rows: Vec<ItemDayRow>,
    live: &[amtracker_core::domain::NormalizedListing],
    min_samples: u32,
    catalog: Arc<FakeCatalog>,
) -> (Arc<OpportunityService>, Arc<CountingHistory>, Arc<CountingSales>, Arc<MutableClock>) {
    let history = Arc::new(CountingHistory::new(rows));
    let sales = Arc::new(CountingSales::default());
    let clock = MutableClock::new(now);
    let snapshots = Arc::new(FakeSnapshots::new());
    snapshots
        .record(
            &NewSnapshot {
                target: target().id,
                kind: PayloadKind::Commodities,
                fetched_at: now,
                source_last_modified: None,
                entry_count: u64::try_from(live.len()).unwrap_or(u64::MAX),
                dropped_count: 0,
                dropped_reasons: BTreeMap::new(),
                status: SnapshotStatus::Ok,
            },
            live,
            b"live".as_slice(),
        )
        .expect("record the live snapshot");
    let mut config = opportunity_config();
    config.opportunities.min_samples = min_samples;
    let service = Arc::new(OpportunityService::new(
        history.clone(),
        sales.clone(),
        snapshots,
        catalog,
        clock.clone(),
        &config,
    ));
    (service, history, sales, clock)
}

/// One busy day of item 1: a thousand listings around 100 000, plus a single
/// listing at 1 copper (a stack of 72) seen at some point that day.
fn troll_day_row() -> ItemDayRow {
    ItemDayRow {
        item: item(1),
        category: Category::Commodity,
        day: utc_day(1_000_000),
        listing_count: 1_000,
        qty_sum: 1_000,
        min: 1,
        min_qty: 72,
        p05: 90_000,
        median: 100_000,
        qty_median: 100_000,
        mad: 5_000,
    }
}

/// The day fold never forgets a listing, so a 1-copper sighting stays under
/// today's floor whether or not it is still listed. The ranking is LIVE: it
/// takes the newest snapshot's floor, and the gone bargain is reported where
/// it belongs — on the gone-today list, not as a buyable deal.
#[test]
fn a_gone_troll_listing_is_a_missed_deal_not_a_live_one() {
    let target = TargetId("us-4".into());
    // Newest snapshot: the 1-copper stack is gone; singles at 95 000 remain.
    let live: Vec<amtracker_core::domain::NormalizedListing> =
        (0..20).map(|n| listing(7_000 + n, &item(1), 95_000, 1)).collect();
    let (service, _history, _sales, _clock) =
        opportunity_fixture_with(1_000_000, vec![troll_day_row()], &live);

    let ranked = service
        .opportunities(&target, Category::Commodity, 0.0, 50, OpportunitySort::Score)
        .expect("ranked");
    let live_row = ranked.first().expect("rankable");
    assert_eq!(live_row.floor_now, 95_000, "the live floor is what the newest snapshot lists");
    assert_eq!(live_row.floor_qty, 20, "every remaining single sits at that price");
    assert_eq!(live_row.listed_now, 20);
    assert_eq!(live_row.discount, 0.05, "5% under the 100 000 value, not 100%");

    let missed = service.missed_deals(&target, Category::Commodity, 0.0, 50).expect("missed");
    assert_eq!(missed.len(), 1, "the gone bargain is reported, not hidden");
    assert_eq!(missed[0].item, item(1));
    assert_eq!(missed[0].seen_floor, 1);
    assert_eq!(missed[0].seen_floor_qty, 72, "the listing's own quantity travels with it");
    assert_eq!(missed[0].live_floor, Some(95_000));
    assert_eq!(missed[0].discount, 1.0);
    assert_eq!(
        missed[0].reliability,
        Some(0.25),
        "the scripted rate for item 1 travels with the gone deal"
    );
}

/// A cheap listing that IS listed is the deal: nothing is smoothed away.
#[test]
fn a_live_cheap_listing_ranks_at_its_real_price() {
    let target = TargetId("us-4".into());
    let mut live: Vec<amtracker_core::domain::NormalizedListing> =
        (0..20).map(|n| listing(7_000 + n, &item(1), 95_000, 1)).collect();
    live.push(listing(6_500, &item(1), 1, 72));
    let (service, _history, _sales, _clock) =
        opportunity_fixture_with(1_000_000, vec![troll_day_row()], &live);

    let ranked = service
        .opportunities(&target, Category::Commodity, 0.0, 50, OpportunitySort::Score)
        .expect("ranked");
    let deal = ranked.first().expect("rankable");
    assert_eq!(deal.floor_now, 1, "buyable right now at the price it asks");
    assert_eq!(deal.floor_qty, 72);
    assert_eq!(deal.discount, 1.0);

    let missed = service.missed_deals(&target, Category::Commodity, 0.0, 50).expect("missed");
    assert!(
        missed.is_empty(),
        "the cheapest sighting of the day is still listed: nothing is missed"
    );
}

/// Gone-today rows respect the discount floor and the evidence gate.
#[test]
fn missed_deals_filter_by_discount_and_evidence() {
    let target = TargetId("us-4".into());
    let today = utc_day(1_000_000);
    // Item 1: today's fold floor 80 000 under a 100 000 value (a 20% gap);
    // item 3: a 90% gap but only five listings of evidence all week.
    let rows = vec![
        day_row(1, today - 1, 50, 100_000, 100_000),
        day_row(1, today, 50, 80_000, 100_000),
        day_row(3, today, 5, 10_000, 100_000),
    ];
    let live = vec![listing(7_000, &item(1), 100_000, 1), listing(7_100, &item(3), 100_000, 1)];
    // The evidence floor is the production default, 30 listings.
    let (service, _history, _sales, _clock) = opportunity_fixture_at(1_000_000, rows, &live, 30);

    let at_default = service.missed_deals(&target, Category::Commodity, 0.25, 50).expect("missed");
    assert!(
        at_default.is_empty(),
        "a 20% gap is ordinary turnover; thin evidence never lists: {at_default:?}"
    );
    let loose = service.missed_deals(&target, Category::Commodity, 0.1, 50).expect("missed");
    assert_eq!(loose.len(), 1, "only item 1 clears the evidence floor");
    assert_eq!(loose[0].item, item(1));
    assert_eq!(loose[0].discount, 0.2);
    assert_eq!(loose[0].reliability, Some(0.25));
    assert_eq!(
        service.missed_deals(&target, Category::Commodity, 0.1, 50).expect("missed").len(),
        1,
        "item 3's 90% gap on five listings stays out at any floor"
    );
}

/// An empty newest snapshot (a maintenance dump) proves nothing: no live
/// rows, and no "gone" rows either.
#[test]
fn an_empty_snapshot_ranks_nothing_and_misses_nothing() {
    let target = TargetId("us-4".into());
    let (service, _history, _sales, _clock) =
        opportunity_fixture_with(1_000_000, scan_day_rows(), &[]);
    assert_eq!(
        service
            .opportunities(&target, Category::Commodity, 1.0, 50, OpportunitySort::Score)
            .expect("ranked"),
        Vec::new(),
        "nothing is listed: nothing ranks"
    );
    assert_eq!(
        service.missed_deals(&target, Category::Commodity, 0.0, 50).expect("missed"),
        Vec::new(),
        "an empty snapshot proves nothing is gone either"
    );
}

/// No sale evidence is not a proven non-seller: such rows keep `reliability`
/// `None` and score at the scan's median known rate instead of at zero.
#[test]
fn unknown_sale_rates_rank_at_the_median_known_rate() {
    let target = TargetId("us-4".into());
    let (service, _history, _sales, _clock) = opportunity_fixture(1_000_000);
    let ranked = service
        .opportunities(&target, Category::Commodity, 1.0, 50, OpportunitySort::Score)
        .expect("ranked");
    // CountingSales scripts item 1 at 0.25 and nothing for item 2, so the
    // prior is that single known rate.
    assert_eq!(ranked[0].item, item(1));
    assert_eq!(ranked[0].reliability, Some(0.25));
    assert_eq!(ranked[1].reliability, None, "no evidence is reported as such");
    // discount 0.053, churn 300/7 against the 50 anchor, stability 1 - 500/95 000,
    // reliability at the 0.25 prior — a geometric mean of about 0.198.
    assert!((ranked[1].score - 0.198).abs() < 0.002, "score {}", ranked[1].score);
}

/// Live rows carry the ledger evidence next to the rate: the sold/expired
/// counts behind it, days of supply at the fortnight's sale pace, where the
/// live floor sits against the previous month's daily lows, and the vendor
/// floor — none of which moves the score.
#[test]
fn live_rows_carry_ledger_counts_supply_low_rank_and_the_vendor_floor() {
    let target = TargetId("us-4".into());
    let now = 1_000_000;
    let catalog = Arc::new(FakeCatalog::default());
    // Item 1's floor (55 000) is at or under its vendor price; item 2's is not.
    *catalog.sell_prices.lock().unwrap() = HashMap::from([(1, 60_000), (2, 10_000)]);
    let (service, history, sales, _clock) =
        opportunity_fixture_all(now, scan_day_rows(), &live_listings(), 1, Arc::clone(&catalog));
    // Item 1: 140 units sold over the fortnight = 10 a day; ten single-unit
    // listings are listed → one day of supply. Six prior daily lows, all above
    // the live floor → a 30-day low. Item 2: no ledger rows at all.
    sales.set_units(&[(1, 140)]);
    history.set_lows(1, utc_day(now), &[100_000, 90_000, 120_000, 110_000, 95_000, 130_000]);

    let ranked = service
        .opportunities(&target, Category::Commodity, 0.0, 50, OpportunitySort::Score)
        .expect("ranked");
    let (first, second) = (&ranked[0], &ranked[1]);
    assert_eq!((first.item.clone(), second.item.clone()), (item(1), item(2)));
    assert_eq!((first.sold_count, first.expired_count), (Some(1), Some(3)));
    assert_eq!(first.reliability, Some(0.25), "the rate is the counts' ratio");
    assert_eq!(first.supply_days, Some(1.0), "10 listed ÷ 10 sold a day");
    assert_eq!(first.low_rank_30d, Some(1.0), "every prior day sat above the live floor");
    assert_eq!(first.vendor_price, Some(60_000));
    assert!(first.at_vendor_floor(), "55 000 ≤ the 60 000 vendor price");

    assert_eq!((second.sold_count, second.expired_count), (None, None), "no ledger evidence");
    assert_eq!(second.supply_days, None);
    assert_eq!(second.low_rank_30d, None, "no daily lows scripted for item 2");
    assert_eq!(second.vendor_price, Some(10_000));
    assert!(!second.at_vendor_floor(), "90 000 is a market price, not a vendor one");
    // The informational fields never enter the score: the rows rank exactly as
    // the counts-only fixture does.
    let (plain, _history, _sales, _clock) = opportunity_fixture(now);
    let plain = plain
        .opportunities(&target, Category::Commodity, 0.0, 50, OpportunitySort::Score)
        .expect("ranked");
    assert_eq!(
        (first.score, second.score),
        (plain[0].score, plain[1].score),
        "evidence fields are not score inputs"
    );
}

/// A partial month still ranks, under the history floor it stays silent, and
/// the gone-today list carries the counts too.
#[test]
fn low_rank_needs_a_week_of_lows_and_missed_deals_carry_the_counts() {
    let target = TargetId("us-4".into());
    let now = 1_000_000;
    let today = utc_day(now);
    // Item 1 seen today at 50 000 with the live floor at 60 000: a gone deal.
    let rows = vec![day_row(1, today, 50, 50_000, 100_000)];
    let live = (0..10).map(|n| listing(7_000 + n, &item(1), 60_000, 1)).collect::<Vec<_>>();
    let (service, history, _sales, clock) = opportunity_fixture_with(now, rows, &live);
    history.set_lows(1, today, &[55_000, 70_000, 80_000, 90_000, 100_000]);

    let ranked = service
        .opportunities(&target, Category::Commodity, 0.0, 50, OpportunitySort::Score)
        .expect("ranked");
    assert_eq!(ranked[0].low_rank_30d, Some(0.8), "four of five prior days sat above 60 000");
    let missed = service.missed_deals(&target, Category::Commodity, 0.0, 50).expect("missed");
    assert_eq!(missed[0].seen_floor, 50_000);
    assert_eq!((missed[0].sold_count, missed[0].expired_count), (Some(1), Some(3)));

    // Four days cannot place a price inside a month. The context is cached
    // for an hour, so the changed script only lands once that has passed.
    history.set_lows(1, today, &[55_000, 70_000, 80_000, 90_000]);
    clock.advance(3601);
    service.refresh(&target, Category::Commodity).expect("refresh");
    let ranked = service
        .opportunities(&target, Category::Commodity, 0.0, 50, OpportunitySort::Score)
        .expect("ranked");
    assert_eq!(ranked[0].low_rank_30d, None, "under the history floor");
}

/// The month of daily lows is the heaviest read behind the ranking: it is
/// read once per scan on a cold cache, then at most once an hour however often
/// the scan refreshes, and a scan re-read of the day rows never drags it along.
#[test]
fn the_low_context_is_read_hourly_not_per_scan() {
    let target = TargetId("us-4".into());
    let (service, history, _sales, clock) = opportunity_fixture(1_000_000);
    assert_eq!(history.daily_lows_calls(), 0, "nothing read before the first scan");

    service.refresh(&target, Category::Commodity).expect("first refresh");
    assert_eq!(history.daily_lows_calls(), 1, "the cold context is read once");

    // Two more scan refreshes inside the hour: day rows re-read, lows cached.
    clock.advance(3601);
    service.refresh(&target, Category::Commodity).expect("second refresh");
    clock.advance(31);
    service.refresh(&target, Category::Commodity).expect("third refresh");
    assert_eq!(history.item_day_rows_calls(), 3, "every scan re-reads the day rows");
    assert_eq!(history.daily_lows_calls(), 2, "the lows were re-read once, when the hour passed");
}

/// The scan's live floors describe exactly the snapshot the page names.
#[test]
fn live_snapshot_names_the_scan_source() {
    let target = TargetId("us-4".into());
    let (service, _history, _sales, _clock) = opportunity_fixture(1_000_000);
    assert_eq!(
        service.live_snapshot(&target, Category::Commodity),
        None,
        "no scan yet, no snapshot to name"
    );
    service.refresh(&target, Category::Commodity).expect("refresh");
    let live =
        service.live_snapshot(&target, Category::Commodity).expect("the scan names its snapshot");
    assert_eq!(live.fetched_at, 1_000_000);
    assert_eq!(live.source_last_modified, None);
}

#[test]
fn stale_snapshot_is_still_served_without_recompute() {
    let target = TargetId("us-4".into());
    let ttl = amtracker_core::services::opportunity::SCAN_TTL_SECONDS;
    let (service, history, sales, clock) = opportunity_fixture(1_000_000);
    service.refresh(&target, Category::Commodity).expect("refresh");
    assert_eq!(service.snapshot_age_secs(&target, Category::Commodity), Some(0));

    // Past the scheduler TTL but far inside the staleness backstop: the
    // stale snapshot keeps serving.
    clock.advance(ttl + 60);
    assert_eq!(service.snapshot_age_secs(&target, Category::Commodity), Some(ttl + 60));

    service
        .opportunities(&target, Category::Commodity, 1.0, 50, OpportunitySort::Score)
        .expect("ranked from the stale snapshot");
    service.overview(&target, Category::Commodity, 15).expect("overview from the stale snapshot");
    assert_eq!(history.item_day_rows_calls(), 1, "a stale snapshot must not recompute inline");
    assert_eq!(sales.sale_counts_each_calls(), 1);
}

#[test]
fn cold_cache_falls_back_to_inline_compute() {
    let target = TargetId("us-4".into());
    let (service, history, sales, _clock) = opportunity_fixture(1_000_000);

    let ranked = service
        .opportunities(&target, Category::Commodity, 1.0, 50, OpportunitySort::Score)
        .expect("ranked");
    assert_eq!(ranked.len(), 2);
    assert_eq!(history.item_day_rows_calls(), 1, "cold cache computes inline");
    assert_eq!(sales.sale_counts_each_calls(), 1);

    // The inline compute also seeds the cache: the next request reads nothing.
    service.overview(&target, Category::Commodity, 15).expect("overview");
    assert_eq!(history.item_day_rows_calls(), 1);
    assert_eq!(sales.sale_counts_each_calls(), 1);
}

#[test]
fn refresh_debounces_inside_the_window_and_recomputes_outside() {
    let target = TargetId("us-4".into());
    let (service, history, sales, clock) = opportunity_fixture(1_000_000);
    let covered = service.refresh(&target, Category::Commodity).expect("first refresh");
    assert_eq!(covered, 2);

    clock.advance(10);
    let covered = service.refresh(&target, Category::Commodity).expect("debounced refresh");
    assert_eq!(covered, 2, "debounced refresh reports the cached coverage");
    assert_eq!(history.item_day_rows_calls(), 1, "inside the debounce window no work happens");
    assert_eq!(sales.sale_counts_each_calls(), 1);

    clock.advance(21); // 31s after the first refresh
    let covered = service.refresh(&target, Category::Commodity).expect("post-debounce refresh");
    assert_eq!(covered, 2);
    assert_eq!(history.item_day_rows_calls(), 2, "outside the window the scan recomputes");
    assert_eq!(sales.sale_counts_each_calls(), 2);
}

#[test]
fn a_failed_refresh_keeps_the_previous_snapshot_serving() {
    let target = TargetId("us-4".into());
    let (service, history, sales, clock) = opportunity_fixture(1_000_000);
    service.refresh(&target, Category::Commodity).expect("first refresh");

    clock.advance(31); // past the debounce, so the next refresh really runs
    sales.set_sale_counts_each_failure(true);
    assert!(
        service.refresh(&target, Category::Commodity).is_err(),
        "the failed sales lookup surfaces as an Err"
    );

    // The failed pass must not evict or poison the cached artifact: ranking
    // and overview keep serving the previous snapshot without store reads.
    let ranked = service
        .opportunities(&target, Category::Commodity, 1.0, 50, OpportunitySort::Score)
        .expect("stale ranked");
    assert_eq!(ranked.len(), 2);
    service.overview(&target, Category::Commodity, 15).expect("stale overview");
    assert_eq!(
        history.item_day_rows_calls(),
        2,
        "the failed attempt re-read history before the sales step failed"
    );
    assert_eq!(sales.sale_counts_each_calls(), 2, "the failed attempt counted");
}

#[test]
fn snapshot_age_is_none_until_a_scan_exists() {
    let target = TargetId("us-4".into());
    let (service, _history, _sales, _clock) = opportunity_fixture(1_000_000);
    assert_eq!(
        service.snapshot_age_secs(&target, Category::Commodity),
        None,
        "cold cache has no age"
    );
    service.refresh(&target, Category::Commodity).expect("refresh");
    assert_eq!(service.snapshot_age_secs(&target, Category::Commodity), Some(0));
}

#[test]
fn requests_self_heal_once_a_snapshot_passes_the_backstop() {
    let target = TargetId("us-4".into());
    let ttl = amtracker_core::services::opportunity::SCAN_TTL_SECONDS;
    let (service, history, sales, clock) = opportunity_fixture(1_000_000);
    service.refresh(&target, Category::Commodity).expect("refresh");

    // A dead scheduler would leave the snapshot aging forever; past six TTLs
    // the request path recomputes inline instead of serving it.
    clock.advance(ttl * 6 + 1);
    let ranked = service
        .opportunities(&target, Category::Commodity, 1.0, 50, OpportunitySort::Score)
        .expect("ranked");
    assert_eq!(ranked.len(), 2);
    assert_eq!(history.item_day_rows_calls(), 2, "the backstop recomputed inline");
    assert_eq!(sales.sale_counts_each_calls(), 2);
    assert_eq!(
        service.snapshot_age_secs(&target, Category::Commodity),
        Some(0),
        "the backstop seeds a fresh scan"
    );
}

/// Builds one fold with a single auction for the given item on no particular
/// day; callers pick the storage day via `save_fold`.
fn fold_with(item: &ItemRef, price: i64, qty: i64) -> DayFold {
    let mut fold = DayFold::new(item.clone());
    fold.apply(&[listing(1, item, price, qty)]);
    fold
}

#[test]
fn bulk_block_paths_match_the_per_item_paths() {
    let today = 1_000_000; // utc day 11
    let target = TargetId("us-4".into());
    let item1 = item(1);
    let item2 = item(2);
    let variant_a = ItemRef::Pet { species: 2546, level: 1, quality: 3, breed: 11 };
    let variant_b = ItemRef::Pet { species: 2546, level: 7, quality: 3, breed: 5 };

    let history = Arc::new(FakeHistory::default());
    // item1: three days at two price points; item2: one day.
    for offset in 0..3 {
        let mut fold = DayFold::new(item1.clone());
        fold.apply(&[listing(offset, &item1, 100, 1), listing(1_000 + offset, &item1, 120, 2)]);
        history
            .save_fold(&target, &item1, utc_day(today) - offset, Category::Commodity, &fold)
            .expect("save fold");
    }
    history
        .save_fold(&target, &item2, utc_day(today), Category::Commodity, &fold_with(&item2, 90, 4))
        .expect("save fold");
    // Pet variants: each contributes to the shared species population, one
    // of them on a previous day.
    history
        .save_fold(
            &target,
            &variant_a,
            utc_day(today),
            Category::Pet,
            &fold_with(&variant_a, 200, 1),
        )
        .expect("save fold");
    history
        .save_fold(
            &target,
            &variant_b,
            utc_day(today) - 1,
            Category::Pet,
            &fold_with(&variant_b, 220, 3),
        )
        .expect("save fold");

    let sales = Arc::new(FakeSales::default());
    sales.rates.lock().unwrap().insert(item1.clone(), 0.25);
    let metrics = Arc::new(amtracker_core::services::metrics::MetricsService::new(
        history,
        Arc::new(FakeCache::default()),
        sales,
        Arc::new(FixedClock(today)),
    ));

    for span in [Span::D1, Span::D7, Span::D30] {
        let singles = vec![item1.clone(), item2.clone()];
        let bulk =
            metrics.blocks(&target, &singles, Category::Commodity, span).expect("bulk blocks");
        assert_eq!(
            bulk.first().cloned().flatten(),
            metrics.block(&target, &item1, Category::Commodity, span).expect("block 1")
        );
        assert_eq!(
            bulk.get(1).cloned().flatten(),
            metrics.block(&target, &item2, Category::Commodity, span).expect("block 2")
        );

        let group = vec![variant_a.clone(), variant_b.clone()];
        let merged_bulk = metrics
            .blocks_merged(&target, &[group.as_slice()], Category::Pet, span)
            .expect("bulk merged");
        let merged_one =
            metrics.block_merged(&target, &group, Category::Pet, span).expect("merged");
        assert_eq!(merged_bulk.first().cloned().flatten(), merged_one);
    }

    // The merged pet population pools both variants: d7 folds two auctions
    // at 200×1 and 220×3, so the nearest-rank median is 220.
    let d7 = metrics
        .block_merged(&target, &[variant_a.clone(), variant_b.clone()], Category::Pet, Span::D7)
        .expect("merged d7")
        .expect("pet population has data");
    assert_eq!(d7.n, 2);
    assert_eq!(d7.median, 210);
}

// --------------------------------------------------------- scan facts (feed v4)

/// The fact view is the ranking's own evidence, by identity: the value, today's
/// median against the days before, the seen-today sighting, the ledger counts,
/// units sold, the month of lows, the day of the last listing and the vendor
/// floor — and `None` for an identity the scan holds no row for.
#[test]
fn scan_facts_expose_the_rankings_evidence_per_identity() {
    let now = 1_000_000;
    let (service, history, sales, _clock) = opportunity_fixture(now);
    // Scripted with the days in no particular order, newest first: the view
    // hands the month back oldest day first, as a sparkline reads it.
    history.set_lows(1, utc_day(now), &[130_000, 110_000, 120_000]);
    sales.set_units(&[(1, 140)]);
    let facts = service.facts(&target().id, Category::Commodity).expect("facts");

    let one = facts.get(&item(1)).expect("item 1 has a scan row");
    assert_eq!((one.value7, one.samples7), (110_000, 2_000), "the 7-day value and its evidence");
    assert_eq!(one.sold_median14, None, "nothing priced has sold");
    assert_eq!(
        (one.median_now, one.median_prev),
        (110_000, 90_000.0),
        "today against the day before"
    );
    assert_eq!(one.seen_today, Some((55_000, 1)));
    assert_eq!(one.counts, Some(amtracker_core::domain::SaleCounts { sold: 1, expired: 3 }));
    assert_eq!(one.sold_units, Some(140));
    assert_eq!(one.lows, [120_000, 110_000, 130_000], "oldest day first");
    // The newest of the three scripted days, whichever way round they arrived.
    assert_eq!(
        one.last_listed_day,
        Some(utc_day(now) - 1),
        "the newest fold day dates the last listing"
    );
    assert_eq!(one.vendor_price, None, "the default catalog knows no price");

    let two = facts.get(&item(2)).expect("item 2 has a scan row");
    assert_eq!(
        (two.counts, two.sold_units, two.lows, two.last_listed_day),
        (None, None, &[][..], None)
    );
    assert!(facts.get(&item(99)).is_none(), "no row, no facts");
    assert_eq!(facts.computed_at(), now);
}

/// A fold row for today dates the last listing without entering the low
/// series: the indicator keeps comparing the live floor against the days
/// BEFORE today, so a today-row — even one under the live floor — moves
/// neither the rank nor the sparkline. An identity with nothing but a
/// today-row is still dated: no series, today as its last listing.
#[test]
fn a_today_row_dates_the_last_listing_without_entering_the_lows() {
    let target = TargetId("us-4".into());
    let now = 1_000_000;
    let today = utc_day(now);
    let (service, history, _sales, _clock) = opportunity_fixture(now);
    // Item 1: six prior days, all above its 55 000 live floor, then today's
    // row under it — handed over last, as any store might order its rows.
    // (`set_lows` scripts newest first; the view hands back oldest first.)
    history.set_lows(1, today, &[100_000, 90_000, 120_000, 110_000, 95_000, 130_000]);
    history.add_low(1, today, 40_000);
    // Item 2: listed in today's fold only.
    history.add_low(2, today, 70_000);

    let facts = service.facts(&target, Category::Commodity).expect("facts");
    let one = facts.get(&item(1)).expect("item 1 has a scan row");
    assert_eq!(
        one.lows,
        [130_000, 95_000, 110_000, 120_000, 90_000, 100_000],
        "today stays out of the series, and the days stay oldest first"
    );
    assert_eq!(one.last_listed_day, Some(today), "the newest day wins over the last row's");
    let two = facts.get(&item(2)).expect("item 2 has a scan row");
    assert_eq!(
        (two.lows, two.last_listed_day),
        (&[][..], Some(today)),
        "a today-row alone dates it"
    );

    // The rank still ignores today: all six prior days sit above the floor.
    let ranked = service
        .opportunities(&target, Category::Commodity, 0.0, 50, OpportunitySort::Score)
        .expect("ranked");
    assert_eq!(ranked[0].item, item(1));
    assert_eq!(
        ranked[0].low_rank_30d,
        Some(1.0),
        "a today low under the floor is not a prior day's"
    );
    assert_eq!(ranked[1].item, item(2));
    assert_eq!(ranked[1].low_rank_30d, None, "a today-row alone is no history");
}

/// Ranks derived from a fact view are the ranking's own — the same rows, in
/// the same order, as the cached-scan entry point answers — so a feed record's
/// rank and the deals page can never disagree.
#[test]
fn ranks_from_a_fact_view_match_the_ranking() {
    let now = 1_000_000;
    let (service, _history, _sales, _clock) = opportunity_fixture(now);
    let facts = service.facts(&target().id, Category::Commodity).expect("facts");

    let ranked = service
        .opportunities(&target().id, Category::Commodity, 0.0, 10, OpportunitySort::Score)
        .expect("ranked");
    let from_view =
        service.opportunities_in(&facts, Category::Commodity, 0.0, 10, OpportunitySort::Score);

    assert_eq!(from_view, ranked);
    assert_eq!(from_view.len(), 2, "both fixture items are listed and rankable");
    // The view's own floor and value are what the rank was computed from.
    let first = from_view.first().expect("a ranked row");
    let facts_of_first = facts.get(&first.item).expect("the ranked row has facts");
    assert_eq!(facts_of_first.value7, first.value7);
    assert_eq!(facts_of_first.sold_median14, first.sold_median14);
    assert_eq!(facts_of_first.vendor_price, first.vendor_price);
}

/// A filter applied to the view behaves like the same filter on the ranking.
#[test]
fn ranks_from_a_fact_view_keep_the_ranking_filters() {
    let now = 1_000_000;
    let (service, _history, _sales, _clock) = opportunity_fixture(now);
    let facts = service.facts(&target().id, Category::Commodity).expect("facts");

    // Nothing churns a thousand listings a day under the churn anchor.
    let none =
        service.opportunities_in(&facts, Category::Commodity, 1_000.0, 10, OpportunitySort::Score);
    assert_eq!(none.len(), 0, "the churn floor still applies");
    // A limit of one keeps only the top-ranked row.
    let top = service.opportunities_in(&facts, Category::Commodity, 0.0, 1, OpportunitySort::Score);
    assert_eq!(top.len(), 1);
    assert_eq!(
        top.first().map(|row| &row.item),
        service
            .opportunities(&target().id, Category::Commodity, 0.0, 10, OpportunitySort::Score)
            .expect("ranked")
            .first()
            .map(|row| &row.item)
    );
}

// ------------------------------------------------------- snapshot browsing

fn browse_snapshot(target: &TargetId, kind: PayloadKind, at: i64) -> NewSnapshot {
    NewSnapshot {
        target: target.clone(),
        kind,
        fetched_at: at,
        source_last_modified: None,
        entry_count: 3,
        dropped_count: 0,
        dropped_reasons: BTreeMap::new(),
        status: SnapshotStatus::Ok,
    }
}

fn browse_listing(
    auction_id: i64,
    item: &ItemRef,
    price: i64,
) -> amtracker_core::domain::NormalizedListing {
    amtracker_core::domain::NormalizedListing {
        auction_id,
        item_ref: item.clone(),
        kind: ListingKind::Commodity,
        quantity: 1,
        unit_price: price,
        bid: None,
        time_left: TimeLeftBand::Long,
        context: None,
        bonus_lists: Vec::new(),
    }
}

/// The viewer's snapshot resolution: absent id serves the newest snapshot of
/// the pair, an explicit id must exist AND match the pair, and missing data
/// is a distinct error from a malformed link.
#[test]
fn snapshot_browse_resolves_latest_and_validates_pins() {
    let snapshots = Arc::new(FakeSnapshots::new());
    let t1 = TargetId("us-4".into());
    let t2 = TargetId("eu-9".into());
    let first = snapshots
        .record(&browse_snapshot(&t1, PayloadKind::Commodities, 1_000), &[], b"a")
        .expect("record first");
    let second = snapshots
        .record(&browse_snapshot(&t1, PayloadKind::Commodities, 2_000), &[], b"b")
        .expect("record second");
    snapshots
        .record(&browse_snapshot(&t2, PayloadKind::Auctions, 3_000), &[], b"c")
        .expect("record other pair");
    let service = SnapshotBrowseService::new(snapshots);

    let latest = service.resolve(&t1, PayloadKind::Commodities, None).expect("latest");
    assert_eq!(latest.id, second, "absent id serves the newest snapshot");

    let pinned = service.resolve(&t1, PayloadKind::Commodities, Some(first)).expect("pinned");
    assert_eq!(pinned.id, first, "an explicit id pins the historical view");

    assert_eq!(
        service.resolve(&t1, PayloadKind::Commodities, Some(999)),
        Err(BrowseError::UnknownSnapshot),
        "unknown ids are their own error"
    );
    assert_eq!(
        service.resolve(&t1, PayloadKind::Auctions, Some(first)),
        Err(BrowseError::SnapshotMismatch),
        "a real id for another pair is a malformed link"
    );
    assert_eq!(
        service.resolve(&TargetId("bogus".into()), PayloadKind::Commodities, None),
        Err(BrowseError::NoSnapshots),
        "no data is distinct from a bad link"
    );
}

/// The service clamps pages into the non-empty range (stale next links land
/// on real data) and passes filters/sort/direction through to the port.
#[test]
fn snapshot_browse_clamps_pages_and_passes_the_query_through() {
    let snapshots = Arc::new(FakeSnapshots::new());
    let t1 = TargetId("us-4".into());
    let item = ItemRef::Item { item_id: 2589 };
    let pet = ItemRef::Pet { species: 42, level: 3, quality: 2, breed: 5 };
    let listings = [
        browse_listing(1, &item, 300),
        browse_listing(2, &item, 100),
        browse_listing(3, &pet, 200),
    ];
    let snapshot_id = snapshots
        .record(&browse_snapshot(&t1, PayloadKind::Commodities, 1_000), &listings, b"a")
        .expect("record");
    let service = SnapshotBrowseService::new(snapshots);

    let default_query = ListingQuery {
        name_prefix: None,
        item_id: None,
        class: None,
        quality: None,
        sort: ListingSortKey::Price,
        desc: false,
        page: 1,
    };

    let page = service
        .page(&amtracker_core::domain::Flavor::default(), snapshot_id, default_query.clone())
        .expect("page");
    let prices: Vec<i64> = page.rows.iter().map(|row| row.unit_price).collect();
    assert_eq!(prices, [100, 200, 300], "price ascending is the default order");

    let desc_query = ListingQuery { desc: true, ..default_query.clone() };
    let page = service
        .page(&amtracker_core::domain::Flavor::default(), snapshot_id, desc_query)
        .expect("desc");
    let prices: Vec<i64> = page.rows.iter().map(|row| row.unit_price).collect();
    assert_eq!(prices, [300, 200, 100], "descending flips the order");

    let far_query = ListingQuery { page: 99, ..default_query.clone() };
    let page = service
        .page(&amtracker_core::domain::Flavor::default(), snapshot_id, far_query)
        .expect("far page");
    assert_eq!(page.page, 1, "a page beyond the end clamps to the last page");
    assert_eq!(page.rows.len(), 3, "the clamped page still serves rows");

    let zero_query = ListingQuery { page: 0, ..default_query.clone() };
    let page = service
        .page(&amtracker_core::domain::Flavor::default(), snapshot_id, zero_query)
        .expect("zero page");
    assert_eq!(page.page, 1, "page 0 clamps to page 1");

    let pet_query = ListingQuery { item_id: Some(42), ..default_query };
    let page = service
        .page(&amtracker_core::domain::Flavor::default(), snapshot_id, pet_query)
        .expect("item filter");
    assert_eq!(page.total, 0, "an item-id filter never matches pet identities");
}

// ------------------------------------------------------------- sell priority

#[test]
fn sell_priority_ranks_hot_first_and_flags_thin_data() {
    use amtracker_core::services::sell_priority::SellPriorityService;

    let today = 1_000_000; // utc day 11
    let target = TargetId("us-4".into());
    let hot = item(1);
    let dead = item(2);
    let unseen = item(3);

    let watchlist = Arc::new(FakeWatchlist::default());
    for (item, note) in [
        (&dead, Some("stale".to_string())),
        (&hot, Some("prime fish".to_string())),
        (&unseen, None),
    ] {
        watchlist
            .add(&NewWatchlistEntry {
                target: target.clone(),
                item: item.clone(),
                note: note.clone(),
            })
            .expect("add entry");
    }

    let history = Arc::new(FakeHistory::default());
    // `hot`: folds yesterday at 100, today at 150 (momentum +50%).
    for (offset, price) in [(1_i64, 100_i64), (0, 150)] {
        let mut fold = DayFold::new(hot.clone());
        fold.apply(&[listing(10 + offset, &hot, price, 1)]);
        history
            .save_fold(&target, &hot, utc_day(today) - offset, Category::Commodity, &fold)
            .expect("save fold");
    }
    // `dead`: fold only in the week window (yesterday), flat price.
    let mut fold = DayFold::new(dead.clone());
    fold.apply(&[listing(20, &dead, 100, 1)]);
    history
        .save_fold(&target, &dead, utc_day(today) - 1, Category::Commodity, &fold)
        .expect("save fold");

    // `unseen` stays on the watchlist but never gets folds.

    // Trend rows (the fake's separate store): one per fold day, in-window,
    // plus one far outside it that the ranking must exclude.
    let day_row = |item: &ItemRef, offset: i64, median: i64| ItemDayRow {
        item: item.clone(),
        category: Category::Commodity,
        day: utc_day(today) - offset,
        listing_count: 1,
        qty_sum: 1,
        min: median,
        min_qty: 1,
        p05: median,
        median,
        qty_median: median,
        mad: 0,
    };
    *history.item_rows.lock().unwrap() =
        vec![day_row(&hot, 0, 150), day_row(&hot, 1, 100), day_row(&hot, 40, 500)];

    let sales = Arc::new(FakeSales::default());
    sales.rates.lock().unwrap().insert(hot.clone(), 0.8);
    sales.rates.lock().unwrap().insert(dead.clone(), 0.0);
    // `hot` sold today (recency 1.0); `dead` never sold (recency 0).
    sales.recencies.lock().unwrap().insert(
        hot.clone(),
        amtracker_core::domain::SaleRecency { last_sale_day: utc_day(today), closures_since: 0 },
    );

    let metrics = Arc::new(amtracker_core::services::metrics::MetricsService::new(
        history.clone(),
        Arc::new(FakeCache::default()),
        sales.clone(),
        Arc::new(FixedClock(today)),
    ));
    let service =
        SellPriorityService::new(watchlist, metrics, history.clone(), Arc::new(FixedClock(today)));

    let ranked = service.ranked(&target, Category::Commodity).expect("ranked");

    assert_eq!(ranked.len(), 3, "all watchlist entries rank, unscored last");
    assert_eq!(ranked[0].entry.item, hot, "hot fish sells first");
    assert_eq!(ranked[1].entry.item, dead);
    assert_eq!(ranked[2].entry.item, unseen, "no-data entries rank last");

    let score = ranked[0].score.as_ref().expect("hot has data");
    // d7 pools the week's listings (100, 150 → median 125), so momentum is
    // +0.2 and the score is 100 * (0.5*0.8 + 0.3*0.2 + 0.2*1.0) = 66.
    assert!((score.value - 66.0).abs() < 1e-6, "score {}", score.value);
    assert!((score.liquidity - 0.8).abs() < 1e-6);
    assert!((score.momentum - 0.2).abs() < 1e-6);
    assert!((score.recency - 1.0).abs() < 1e-6);
    assert!(ranked[0].thin_data, "one fold per day is thin evidence");
    assert_eq!(ranked[0].now, Some(150));
    assert_eq!(ranked[0].trend.len(), 2, "both fold days sit in the window");
    assert_eq!(ranked[0].trend[0].day, utc_day(today) - 1, "trend rows sort by day");
    assert_eq!(ranked[0].trend[1].median, 150, "the 40-day-old row is outside");

    let dead_score = ranked[1].score.as_ref().expect("dead has fold data");
    assert!((dead_score.value - 0.0).abs() < 1e-6, "no liquidity, no momentum, never sold");
    assert!((dead_score.recency - 0.0).abs() < 1e-6);

    assert!(ranked[2].score.is_none(), "unseen identity cannot be scored");
    assert_eq!(ranked[2].trend.len(), 0);
}

#[test]
fn sell_priority_empty_watchlist_is_empty_and_score_survives_a_missing_week() {
    use amtracker_core::services::sell_priority::SellPriorityService;

    let today = 1_000_000;
    let target = TargetId("us-4".into());
    let watched = item(7);

    let history = Arc::new(FakeHistory::default());
    let mut fold = DayFold::new(watched.clone());
    fold.apply(&[listing(1, &watched, 200, 1)]);
    history.save_fold(&target, &watched, utc_day(today), Category::Item, &fold).expect("save fold");

    let watchlist = Arc::new(FakeWatchlist::default());
    watchlist
        .add(&NewWatchlistEntry { target: target.clone(), item: watched.clone(), note: None })
        .expect("add entry");

    let metrics = Arc::new(amtracker_core::services::metrics::MetricsService::new(
        history.clone(),
        Arc::new(FakeCache::default()),
        Arc::new(FakeSales::default()),
        Arc::new(FixedClock(today)),
    ));
    let service =
        SellPriorityService::new(watchlist, metrics, history.clone(), Arc::new(FixedClock(today)));

    let empty = service.ranked(&TargetId("other".into()), Category::Item).expect("other target");
    assert!(empty.is_empty(), "a target without a watchlist ranks nothing");

    // Today-only fold: d1 exists, d7 is the same 7-day window (so it has
    // data too on this clock) — but a sale-less block still scores with
    // liquidity 0 and recency 0: momentum 0 (flat), all from real blocks.
    let ranked = service.ranked(&target, Category::Item).expect("ranked");
    assert_eq!(ranked.len(), 1);
    let score = ranked[0].score.as_ref().expect("d1 data exists");
    assert!((score.value - 0.0).abs() < 1e-6, "flat price, no sales: score 0");
    assert!(ranked[0].thin_data, "a single auction is thin evidence");
}

#[test]
fn sell_priority_compare_spans_targets_and_marks_the_best_market() {
    use amtracker_core::services::sell_priority::SellPriorityService;

    let today = 1_000_000; // utc day 11
    let alpha = TargetId("alpha".into());
    let beta = TargetId("beta".into());
    let fish = item(1);
    let other = item(2);

    let history = Arc::new(FakeHistory::default());
    // `fish` trades on BOTH targets; pays double on beta today.
    for (target, price) in [(&alpha, 100_i64), (&beta, 200_i64)] {
        let mut fold = DayFold::new(fish.clone());
        fold.apply(&[listing(1, &fish, price, 1)]);
        history
            .save_fold(target, &fish, utc_day(today), Category::Commodity, &fold)
            .expect("save fold");
    }
    // `other` trades on alpha only; beta has no fold for it.
    let mut fold = DayFold::new(other.clone());
    fold.apply(&[listing(2, &other, 50, 1)]);
    history
        .save_fold(&alpha, &other, utc_day(today), Category::Commodity, &fold)
        .expect("save fold");

    // alpha watches only `fish`; beta watches both.
    let watchlist = Arc::new(FakeWatchlist::default());
    watchlist
        .add(&NewWatchlistEntry { target: alpha.clone(), item: fish.clone(), note: None })
        .expect("watch fish on alpha");
    watchlist
        .add(&NewWatchlistEntry { target: beta.clone(), item: fish.clone(), note: None })
        .expect("watch fish on beta");
    watchlist
        .add(&NewWatchlistEntry { target: beta.clone(), item: other.clone(), note: None })
        .expect("watch other on beta");

    let metrics = Arc::new(amtracker_core::services::metrics::MetricsService::new(
        history.clone(),
        Arc::new(FakeCache::default()),
        Arc::new(FakeSales::default()),
        Arc::new(FixedClock(today)),
    ));
    let service =
        SellPriorityService::new(watchlist, metrics, history.clone(), Arc::new(FixedClock(today)));

    let report =
        service.compare(&[alpha.clone(), beta.clone()], Category::Commodity).expect("compare");

    assert_eq!(report.targets, vec![alpha.clone(), beta.clone()]);
    assert_eq!(report.rows.len(), 2, "union of both watchlists");

    // Broadest coverage first: `fish` (watched on both) outranks `other`.
    let fish_row = &report.rows[0];
    assert_eq!(fish_row.item, fish);
    assert_eq!(fish_row.coverage, 2);
    assert_eq!(fish_row.cells[0].now, Some(100));
    assert_eq!(fish_row.cells[1].now, Some(200));
    assert!(fish_row.cells[0].watched);
    assert_eq!(fish_row.best, Some(1), "beta pays double: best sell market");

    let other_row = &report.rows[1];
    assert_eq!(other_row.item, other);
    assert_eq!(other_row.coverage, 1, "only beta watches it");
    assert_eq!(other_row.cells[0].now, Some(50), "market cells exist even unwatched");
    assert!(!other_row.cells[0].watched);
    assert!(other_row.cells[1].now.is_none(), "no fold on beta");
    assert_eq!(other_row.best, Some(0), "alpha is the only market with data");
}

/// The market view exposes the scan's per-item facts by identity — value,
/// evidence, sale rate and live floor — from the same cached scan the ranking
/// reads.
#[test]
fn market_view_serves_per_item_facts_from_the_scan() {
    let target = TargetId("us-4".into());
    let (service, history, _sales, _clock) = opportunity_fixture(1_000_000);

    let view = service.market(&target, Category::Commodity).expect("market view");
    assert_eq!(view.computed_at(), 1_000_000);
    assert_eq!(view.snapshot().map(|live| live.fetched_at), Some(1_000_000));
    let item1 = view.get(&item(1)).expect("item 1 is scanned");
    assert_eq!(item1.value7, 110_000, "the quantity-weighted window value");
    assert_eq!(item1.samples7, 2_000);
    assert_eq!(item1.sale_rate, Some(0.25));
    assert_eq!(
        item1.live.map(|live| (live.floor_price, live.floor_qty, live.listing_count)),
        Some((55_000, 10, 10))
    );
    let item2 = view.get(&item(2)).expect("item 2 is scanned");
    assert_eq!(item2.value7, 95_000);
    assert_eq!(item2.sale_rate, None, "no evidence stays None");
    assert!(view.get(&item(3)).is_none(), "never seen: no row at all");

    assert_eq!(history.item_day_rows_calls(), 1, "the view is one scan");
    drop(service.market(&target, Category::Commodity).expect("second view"));
    assert_eq!(history.item_day_rows_calls(), 1, "and it is served from the cache afterwards");
}

/// Recipe validation names the offending recipe, allows several recipes for
/// one output (alternative reagent sets), and keeps the thresholds in range.
#[test]
fn recipe_validation_rejects_malformed_books() {
    use amtracker_core::domain::{
        Reagent,
        Recipe,
    };

    let recipe = |output: i64, makes: i64, reagents: &[(i64, i64)]| Recipe {
        item: item(output),
        makes,
        reagents: reagents.iter().map(|(id, qty)| Reagent { item: item(*id), qty: *qty }).collect(),
    };
    let check = |recipes: Vec<Recipe>| {
        let mut config = opportunity_config();
        config.crafts.recipes = recipes;
        config.validate().map_err(|error| error.0)
    };
    assert_eq!(
        check(vec![recipe(1, 1, &[(2, 1), (3, 2)]), recipe(1, 2, &[(2, 3)])]),
        Ok(()),
        "alternative recipes for one output are fine"
    );
    assert_eq!(
        check(vec![recipe(1, 0, &[(2, 1)])]).unwrap_err(),
        "recipe for item 1: makes must be at least 1"
    );
    assert_eq!(
        check(vec![recipe(1, 1, &[])]).unwrap_err(),
        "recipe for item 1: at least one reagent is required"
    );
    assert_eq!(
        check(vec![recipe(1, 1, &[(0, 1)])]).unwrap_err(),
        "recipe for item 1: reagent ids and quantities must be positive"
    );
    assert_eq!(
        check(vec![recipe(1, 1, &[(2, 0)])]).unwrap_err(),
        "recipe for item 1: reagent ids and quantities must be positive"
    );
    assert_eq!(
        check(vec![recipe(1, 1, &[(1, 1)])]).unwrap_err(),
        "recipe for item 1: an item cannot be its own reagent"
    );
    assert_eq!(
        check(vec![recipe(1, 1, &[(2, 1), (2, 3)])]).unwrap_err(),
        "recipe for item 1: duplicate reagent 2 — combine the quantities"
    );
    assert_eq!(
        check(vec![recipe(-7, 1, &[(2, 1)])]).unwrap_err(),
        "recipe item id must be positive (got -7)"
    );
    // A chain that crafts back into its own output is a typo, not a craft.
    assert_eq!(
        check(vec![recipe(1, 1, &[(2, 1)]), recipe(2, 1, &[(1, 1)])]).unwrap_err(),
        "recipe for item 1 loops: its own reagents craft back into it"
    );
    assert_eq!(
        check(vec![recipe(1, 1, &[(2, 1)]), recipe(2, 1, &[(3, 1)]), recipe(3, 1, &[(1, 1)]),])
            .unwrap_err(),
        "recipe for item 1 loops: its own reagents craft back into it",
        "a three-step loop is still a loop"
    );
    // One looping ALTERNATIVE route is enough, even next to a clean one.
    assert_eq!(
        check(vec![recipe(1, 1, &[(5, 1)]), recipe(1, 1, &[(2, 1)]), recipe(2, 1, &[(1, 1)]),])
            .unwrap_err(),
        "recipe for item 1 loops: its own reagents craft back into it"
    );
    // A diamond that shares a sub-chain but never returns is fine.
    assert_eq!(
        check(vec![
            recipe(1, 1, &[(2, 1), (3, 1)]),
            recipe(2, 1, &[(4, 1)]),
            recipe(3, 1, &[(4, 1)]),
        ]),
        Ok(()),
        "shared reagents down a chain do not loop"
    );

    let mut config = opportunity_config();
    config.crafts.min_sale_rate = 1.5;
    assert!(config.validate().unwrap_err().0.contains("min_sale_rate"));
    config.crafts.min_sale_rate = 0.2;
    config.crafts.ah_cut_percent = -1.0;
    assert!(config.validate().unwrap_err().0.contains("ah_cut_percent"));
    let defaults = amtracker_core::config::CraftsConfig::default();
    assert_eq!((defaults.min_sale_rate, defaults.ah_cut_percent), (0.2, 5.0));
}

/// The sold median replaces the listing value as the discount reference once
/// enough priced units sold — on the ranked rows and in the market view the
/// crafting and alert lanes read — while thin sold evidence changes nothing.
#[test]
fn sold_median_becomes_the_reference_once_enough_units_sold() {
    let target = TargetId("us-4".into());
    let (service, _history, sales, clock) = opportunity_fixture(1_000_000);
    let ranked = |service: &OpportunityService| {
        service
            .opportunities(&target, Category::Commodity, 1.0, 50, OpportunitySort::Score)
            .expect("ranked")
            .into_iter()
            .find(|row| row.item == item(1))
            .expect("item 1 ranks")
    };
    // Fresh scans only: the refresh path debounces reads closer than 30 s.
    let rescan = |clock: &MutableClock| {
        clock.advance(31);
        service.refresh(&target, Category::Commodity).expect("refresh");
    };

    // Baseline: the 7-day listing value is the reference (55k floor on 110k).
    let row = ranked(&service);
    assert_eq!(row.value_source, ValueSource::Listed);
    assert_eq!((row.sold_median14, row.discount), (None, 0.5));

    // Two units sold at a bargain price: under the evidence floor, so the
    // listing value still rules.
    sales.sold.lock().unwrap().insert(item(1), vec![(1_000, 2)]);
    rescan(&clock);
    let row = ranked(&service);
    assert_eq!(row.value_source, ValueSource::Listed, "a thin sample is not a market");
    assert!(row.sold_median14.is_none());

    // Four units, half at 90k and half at 110k: the sold median (100k) is the
    // reference, and the discount is measured against it.
    sales.sold.lock().unwrap().insert(item(1), vec![(90_000, 2), (110_000, 2)]);
    rescan(&clock);
    let row = ranked(&service);
    assert_eq!(row.value_source, ValueSource::Sold);
    assert_eq!(row.sold_median14, Some(100_000));
    assert_eq!(row.value7, 110_000, "the listing value is still published");
    assert_eq!(row.discount, 0.45, "1 - 55k / 100k, not against the listing value");
    let view = service.market(&target, Category::Commodity).expect("market view");
    let value = view.get(&item(1)).expect("item 1 is scanned");
    assert_eq!((value.reference(), value.value_source()), (100_000, ValueSource::Sold));

    // Items without priced sales keep the listing reference.
    let other = service
        .opportunities(&target, Category::Commodity, 1.0, 50, OpportunitySort::Score)
        .expect("ranked")
        .into_iter()
        .find(|row| row.item == item(2))
        .expect("item 2 ranks");
    assert_eq!(other.value_source, ValueSource::Listed);
}
