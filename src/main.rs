//! Composition root + CLI. The only place that names concrete adapter types;
//! everything else works through `amtracker_core` port traits.

use std::{
    path::{
        Path,
        PathBuf,
    },
    str::FromStr,
    sync::Arc,
    time::Duration,
};

use amtracker_core::{
    config::{
        AuthConfig,
        TrackerConfig,
        VacuumPolicy,
    },
    domain::PayloadKind,
    ports::{
        FeedRenderer,
        ItemInfoPort,
        PriceHistoryRepository,
        SpaceMaintenance,
    },
    services::{
        addon_sync::{
            MarketPlacement,
            ADDON_NAME,
            SLOT_COUNT,
        },
        chain::ChainedItemInfo,
        cycle::IngestCycleService,
        database_export::{
            DatabaseExportService,
            ExportOptions,
        },
        metrics::MetricsService,
    },
};
use amtracker_infra::{
    blizzard_item_info::BlizzardItemInfo,
    blizzard_source::BlizzardSource,
    clock::SystemClock,
    feed::{
        FeedCodec,
        FileFeedPublisher,
    },
    store::{
        AutoVacuum,
        SqliteStore,
    },
    wowhead_item_info::WowheadItemInfo,
};
use amtracker_server::{
    config_file::{
        load_config,
        LoadedConfig,
    },
    web::{
        cache::ResponseCache,
        AppState,
    },
};
use clap::{
    Parser,
    Subcommand,
};

mod observability;

#[derive(Parser)]
#[command(
    name = "auctimogger-tracker",
    version,
    about = "Standalone market memory for the AuctiMogger ecosystem"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Parse and validate a config file, then print a summary.
    ConfigCheck { path: PathBuf },
    /// Write a consistent online backup of the database, then exit.
    Backup {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Run one ingestion cycle now (all targets, or `--target` only).
    Fetch {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        target: Option<String>,
    },
    /// Run the poll loop + web UI.
    Serve {
        #[arg(long)]
        config: PathBuf,
    },
    /// Print the analytics block for one item/span/category (debug aid).
    Metrics {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        target: String,
        #[arg(long)]
        item: i64,
        #[arg(long, default_value = "d1")]
        span: String,
        #[arg(long, default_value = "item")]
        category: String,
    },
    /// Export the market database feed for a target (lua + json).
    ExportFeed {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        target: Option<String>,
        #[arg(long, default_value = "feeds")]
        out: PathBuf,
    },
    /// Compact the database file now: rebuild it without the retained free
    /// pages and truncate the WAL. Safe to attempt against a live `serve`,
    /// but it blocks all writers for its duration — stop `serve` for large
    /// stores. Fails with `SQLITE_BUSY` when another process is mid-write.
    Vacuum {
        #[arg(long)]
        config: PathBuf,
    },
    /// List the Blizzard "Forever" rulesets and their auction houses via
    /// the configured credentials — the discovery aid for choosing
    /// `ruleset_id`/`house_id` in `blizzard-forever` targets. Needs at
    /// least one such target (for region + credentials) in the config.
    ForeverRulesets {
        #[arg(long)]
        config: PathBuf,
    },
    /// Rebuild the permanent intraday hour fold (the item page's when-to-buy
    /// hour view) from the raw window. Hours that already hold fold cells are
    /// skipped — each hour's rebuild is atomic, so only genuinely missing
    /// hours (an interrupted pass, a fresh deployment) are rewritten. With
    /// `--rebuild-since <utc day>` the fold is first cleared from that day on
    /// (clamped to the raw window) so exactly that range is rebuilt: the
    /// repair for hours known to hold incomplete cells. Run it with `serve`
    /// stopped — a live server's retention prune can interleave with the
    /// rebuild. `serve` also runs the plain form at boot.
    BackfillItemHours {
        #[arg(long)]
        config: PathBuf,
        /// UTC day number to clear the fold from before rebuilding (the
        /// numbering the backfill logs use, e.g. `20774`).
        #[arg(long)]
        rebuild_since: Option<i64>,
    },
    /// Install or update the `AuctiMogger` Database addon from a running
    /// tracker: the addon's own files into `<addons-dir>/AuctiMoggerDatabase/`,
    /// then every market the tracker reports into the six slots. A carrier is
    /// verified before it replaces a slot, so nothing lands that the addon
    /// would refuse at load. `/reload` in game loads the new files.
    AddonSync {
        /// Base URL of the tracker (for example `http://127.0.0.1:8080`)
        #[arg(long)]
        url: String,
        /// The game's Interface/AddOns directory
        #[arg(long)]
        addons_dir: PathBuf,
        /// Bind one market to one slot, as <target>=<slot> (1-6); repeatable.
        /// Every other market fills the free slots in the tracker's order.
        #[arg(long = "market", value_name = "TARGET=SLOT")]
        market: Vec<MarketArg>,
        /// Leave the addon's own files alone and sync the markets only
        #[arg(long)]
        no_addon: bool,
        /// Leave the market slots alone and sync the addon's files only
        #[arg(long)]
        no_markets: bool,
        /// Report what would change and write nothing
        #[arg(long)]
        dry_run: bool,
        /// HTTP timeout of one request, in seconds
        #[arg(long, default_value_t = 60)]
        timeout_secs: u64,
    },
}

/// One `--market <target>=<slot>` placement of `addon-sync`.
#[derive(Clone, Debug)]
struct MarketArg {
    target: String,
    slot: u8,
}

impl FromStr for MarketArg {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (target, slot) = text
            .split_once('=')
            .ok_or_else(|| format!("expected <target>=<slot>, got '{text}'"))?;
        let slot = slot
            .trim()
            .parse::<u8>()
            .map_err(|_| format!("the slot of '{text}' is not a whole number"))?;
        if !(1..=SLOT_COUNT).contains(&slot) {
            return Err(format!("the slot of '{text}' is {slot}; the addon has 1-{SLOT_COUNT}"));
        }
        if !amtracker_core::config::is_valid_target_id(target) {
            return Err(format!("'{target}' is not a tracker target id ([a-z0-9][a-z0-9._-]*)"));
        }
        Ok(Self { target: target.to_owned(), slot })
    }
}

fn main() {
    let cli = Cli::parse();
    let code = match cli.command {
        Commands::ConfigCheck { path } => run_config_check(&path),
        Commands::Backup { config, out } => run_backup(&config, &out),
        Commands::Fetch { config, target } => {
            with_observability(&config, |loaded| run_fetch(&loaded.tracker, target.as_deref()))
        }
        Commands::Serve { config } => {
            with_observability(&config, |loaded| run_serve(&loaded.tracker))
        }
        Commands::Metrics { config, target, item, span, category } => {
            with_observability(&config, |loaded| {
                run_metrics(&loaded.tracker, &target, item, &span, &category)
            })
        }
        Commands::ExportFeed { config, target, out } => with_observability(&config, |loaded| {
            run_export_feed(&loaded.tracker, target.as_deref(), &out)
        }),
        Commands::Vacuum { config } => {
            with_observability(&config, |loaded| run_vacuum(&loaded.tracker))
        }
        Commands::ForeverRulesets { config } => {
            with_observability(&config, |loaded| run_forever_rulesets(&loaded.tracker))
        }
        Commands::BackfillItemHours { config, rebuild_since } => {
            with_observability(&config, |loaded| {
                run_backfill_item_hours(&loaded.tracker, rebuild_since)
            })
        }
        Commands::AddonSync {
            url,
            addons_dir,
            market,
            no_addon,
            no_markets,
            dry_run,
            timeout_secs,
        } => run_addon_sync(
            &url,
            &addons_dir,
            market.into_iter().map(MarketPlacement::from).collect(),
            !no_addon,
            !no_markets,
            dry_run,
            timeout_secs,
        ),
    };
    exit(code);
}

/// Loads the config, installs logging/Sentry, runs `command`, and returns
/// its exit code. This frame — not the commands — owns the exit: dropping
/// the guards is what flushes the non-blocking file-log worker, and
/// destructors never run on `process::exit`, so the drop must happen here,
/// before the explicit exit.
fn with_observability(path: &Path, command: impl FnOnce(&LoadedConfig) -> i32) -> i32 {
    let loaded = match load_config(path) {
        Ok(loaded) => loaded,
        // Pre-init: no guards exist yet; the explicit flush only covers the
        // parse error's own reporting path.
        Err(error) => observability::exit_with_flush(1, &format!("error: {error}")),
    };
    let guards = observability::init(&loaded.observability);
    tracing::debug!(config = %path.display(), "configuration loaded");
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "auctimogger-tracker starting");
    let code = command(&loaded);
    drop(guards);
    code
}

/// Single process exit: flush queued Sentry events, then exit. File-log
/// buffers are already drained by `with_observability` dropping the guards.
fn exit(code: i32) -> ! {
    observability::flush();
    std::process::exit(code);
}

fn run_config_check(path: &Path) -> i32 {
    let loaded = match load_config(path) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    let config = &loaded.tracker;
    println!(
        "config ok: {} target(s), catalog source={}",
        config.targets.len(),
        config.catalog.source
    );
    for target in &config.targets {
        println!(
            "  {} : {}, flavor={}, poll commodities={}s auctions={}s",
            target.id,
            target.describe(),
            target.flavor,
            target.poll.commodities_secs,
            target.poll.auctions_secs
        );
    }
    0
}

/// Writes one consistent online backup of the database (`VACUUM INTO`), then
/// exits: safe to run against a live `serve`, since it reads the store like
/// any other client.
///
/// Like `config-check`, this one-shot command installs no tracing
/// subscriber, so `SqliteStore::open`'s open/migration records are not
/// emitted here; failures still print to stderr.
fn run_backup(path: &Path, out: &Path) -> i32 {
    let loaded = match load_config(path) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    let clock: Arc<dyn amtracker_core::ports::ClockPort> = Arc::new(SystemClock);
    let store = match open_store(&loaded.tracker, clock) {
        Ok(store) => store,
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    match store.backup_to(out) {
        Ok(()) => {
            println!("backup written: {}", out.display());
            0
        }
        Err(error) => {
            eprintln!("error: {error}");
            1
        }
    }
}

/// Manual store compaction: stats, one full `VACUUM` (or, on a legacy
/// non-auto-vacuum file under the `incremental` policy, the header
/// conversion which is itself a full `VACUUM`), then a WAL truncate.
/// Safe to attempt against a live `serve` — it fails with `SQLITE_BUSY`
/// instead of corrupting — but the exclusive rebuild blocks writers, so
/// stop `serve` for large stores.
fn run_vacuum(config: &amtracker_core::config::TrackerConfig) -> i32 {
    let clock: Arc<dyn amtracker_core::ports::ClockPort> = Arc::new(SystemClock);
    let store = match open_store(config, clock) {
        Ok(store) => store,
        Err(error) => {
            tracing::error!(error = %error, "store open failed");
            eprintln!("error: {error}");
            return 1;
        }
    };
    let before = match store.space_stats() {
        Ok(stats) => stats,
        Err(error) => {
            eprintln!("error: cannot read store stats: {error}");
            return 1;
        }
    };
    let converted = config.storage.vacuum == VacuumPolicy::Incremental
        && store.auto_vacuum_mode().is_ok_and(|mode| mode == 0);
    let result = if converted {
        println!(
            "converting {} to incremental auto-vacuum (full VACUUM rebuild)...",
            config.storage.database
        );
        store.enable_incremental_auto_vacuum()
    } else {
        store.full_vacuum()
    };
    if let Err(error) = result {
        eprintln!("error: vacuum failed: {error}");
        return 1;
    }
    if let Err(error) = store.checkpoint_wal() {
        eprintln!("warning: WAL checkpoint failed: {error}");
    }
    let after = store.space_stats().unwrap_or(before);
    println!(
        "vacuum complete: {} -> {} bytes ({:.1}% reclaimed, {} free pages remain)",
        before.total_bytes(),
        after.total_bytes(),
        percent_of(before.total_bytes().saturating_sub(after.total_bytes()), before.total_bytes()),
        after.freelist_count
    );
    0
}

/// Lists the Forever rulesets (and each one's auction houses) using the
/// region + credentials of the config's first `blizzard-forever` target —
/// the discovery aid behind `ruleset_id`/`house_id`. Per-ruleset house
/// failures are printed and skipped: one broken ruleset must not hide the
/// rest. Never touches the store.
fn run_forever_rulesets(config: &amtracker_core::config::TrackerConfig) -> i32 {
    let Some(target) = config.targets.iter().find(|target| {
        matches!(target.kind, amtracker_core::config::TargetKind::BlizzardForever { .. })
    }) else {
        eprintln!(
            "error: no blizzard-forever target configured (add one to supply region + credentials)"
        );
        return 1;
    };
    let (region, ruleset_id) = match &target.kind {
        amtracker_core::config::TargetKind::BlizzardForever { region, ruleset_id, .. } => {
            (region.as_str(), *ruleset_id)
        }
        _ => unreachable!("filtered above"),
    };
    let auth =
        target.auth.clone().unwrap_or_else(amtracker_core::config::AuthConfig::default_blizzard);

    let rulesets = match amtracker_infra::blizzard_forever::fetch_rulesets(region, &auth) {
        Ok(rulesets) if rulesets.is_empty() => {
            eprintln!("error: ruleset index returned no rulesets (region '{region}')");
            return 1;
        }
        Ok(rulesets) => rulesets,
        Err(error) => {
            eprintln!("error: ruleset index fetch failed: {error}");
            return 1;
        }
    };
    println!("region {region}: {} ruleset(s)", rulesets.len());
    let mut failures = 0u32;
    for ruleset in &rulesets {
        let name = ruleset.name.as_deref().unwrap_or("?");
        let status = ruleset.status.as_deref().unwrap_or("?");
        let marker = if ruleset.id == ruleset_id { "  <-- config" } else { "" };
        println!("ruleset {} {name} status={status}{marker}", ruleset.id);
        match amtracker_infra::blizzard_forever::fetch_auction_houses(region, ruleset.id, &auth) {
            Ok(houses) => {
                for house in &houses {
                    let name = house.name.as_deref().unwrap_or("?");
                    let key = house.key.as_deref().unwrap_or("-");
                    println!("  house {} {name} (key: {key})", house.id);
                }
                if houses.is_empty() {
                    println!("  (no houses indexed)");
                }
            }
            Err(error) => {
                failures += 1;
                eprintln!("  house index fetch failed: {error}");
            }
        }
    }
    if failures > 0 {
        eprintln!("warning: {failures} ruleset house index(es) could not be read");
    }
    0
}

/// Manual form of `serve`'s boot-time fold reconciliation: rebuilds the
/// permanent intraday hour fold from the raw window, from `rebuild_since` (or
/// the start of the rebuildable window) on. Exact — every rebuilt hour
/// aggregates from all its raw-retained snapshots in one atomic statement,
/// and hours that already hold cells are skipped — so it doubles as the
/// repair tool after an interrupted automatic pass. With `rebuild_since`, the
/// fold is cleared from that day on first, so hours holding *incomplete*
/// cells (the hour a deployment introduced the fold in, say) are rebuilt
/// too; the day is clamped to the raw window, because cells without raw rows
/// cannot come back.
fn run_backfill_item_hours(
    config: &amtracker_core::config::TrackerConfig,
    rebuild_since: Option<i64>,
) -> i32 {
    let clock: Arc<dyn amtracker_core::ports::ClockPort> = Arc::new(SystemClock);
    let store = match open_store(config, clock.clone()) {
        Ok(store) => store,
        Err(error) => {
            tracing::error!(error = %error, "store open failed");
            eprintln!("error: {error}");
            return 1;
        }
    };
    let window_start = amtracker_core::domain::utc_day(clock.now())
        - config.storage.fold_rebuild_window_days()
        + 1;
    let since_day = match rebuild_since {
        Some(day) => {
            let clamped = day.max(window_start);
            if clamped > day {
                tracing::warn!(
                    requested = day,
                    clamped_to = clamped,
                    "rebuild-since predates the raw window: cells older than it cannot be regenerated"
                );
            }
            clamped
        }
        None => window_start,
    };
    if rebuild_since.is_some() {
        for target in &config.targets {
            let removed = match store.clear_item_hours_from(&target.id, since_day) {
                Ok(removed) => removed,
                Err(error) => {
                    tracing::error!(target = %target.id.0, error = %error, "clear item hours failed");
                    eprintln!("error: clear item hours failed: {error}");
                    return 1;
                }
            };
            tracing::info!(
                target = %target.id.0,
                since_day,
                removed,
                "item hour fold cleared for rebuild"
            );
        }
    }
    let started = std::time::Instant::now();
    match store.backfill_item_hours(since_day) {
        Ok(cells) => {
            println!(
                "item hour fold reconciled: {cells} cell(s) from the raw window in {:.1}s",
                started.elapsed().as_secs_f64()
            );
            0
        }
        Err(error) => {
            eprintln!("error: backfill failed: {error}");
            1
        }
    }
}

/// Display percentage of `part` relative to `total`.
#[allow(clippy::cast_precision_loss)] // byte counts far below 2^53: exact
#[must_use]
fn percent_of(part: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        100.0 * part as f64 / total as f64
    }
}

fn run_serve(config: &amtracker_core::config::TrackerConfig) -> i32 {
    // Fail fast BEFORE any state is created: an open mutating API on a
    // non-loopback bind, or missing ingestion credentials, must abort in
    // milliseconds with a message instead of serving a broken instance.
    if let Err(message) = amtracker_server::startup::validate_serve_startup(config) {
        tracing::error!("{message}");
        eprintln!("error: {message}");
        return 1;
    }
    // validate_serve_startup already resolved this once; resolving again is
    // cheap and keeps `serve`'s signature address-typed.
    let bind = match amtracker_server::startup::resolve_bind(&config.server.bind) {
        Ok(bind) => bind,
        Err(message) => {
            tracing::error!("{message}");
            eprintln!("error: {message}");
            return 1;
        }
    };
    let clock: Arc<dyn amtracker_core::ports::ClockPort> = Arc::new(SystemClock);
    let store = match open_store(config, clock.clone()) {
        Ok(store) => store,
        Err(error) => {
            tracing::error!(error = %error, "store open failed");
            eprintln!("error: {error}");
            return 1;
        }
    };
    // One-line startup banner: docker logs / journald should describe the
    // running instance without cross-referencing the config file.
    let targets = config.targets.iter().map(|t| t.id.as_str()).collect::<Vec<_>>().join(",");
    tracing::info!(
        store = %config.storage.database,
        targets = %targets,
        catalog = %config.catalog.source,
        feed_dir = %config.storage.feed_dir,
        raw_retention_days = config.storage.raw_listing_days,
        sight_retention_days = config.storage.sight_retention_days,
        item_hour_retention_days = config.storage.item_hour_retention_days,
        alerts = %alert_delivery_summary(config),
        backup = %backup_summary(config),
        "serve configuration"
    );
    // The largest intraday preset spans 30 days; a shorter fold retention
    // silently gaps the 14d/30d charts, so say it once at boot instead.
    if (1..30).contains(&config.storage.item_hour_retention_days) {
        tracing::warn!(
            item_hour_retention_days = config.storage.item_hour_retention_days,
            "fold retention is below the 30-day when-to-buy preset; the 14d/30d intraday charts will show gapped history"
        );
    }
    let item_info = build_item_info(config);
    let metrics =
        Arc::new(MetricsService::new(store.clone(), store.clone(), store.clone(), clock.clone()));
    let state = build_app_state(config, &clock, &store, &item_info, metrics);

    // Store-backed online-backup writer for the scheduler; the hook keeps the
    // server crate free of the concrete adapter type.
    let backup_hook: amtracker_server::scheduler::BackupHook = {
        let store = store.clone();
        Arc::new(move |path| store.backup_to(path))
    };
    if let Err(error) = amtracker_server::scheduler::spawn(state.clone(), Some(backup_hook)) {
        tracing::error!(error = %error, "scheduler thread failed to start");
        eprintln!("error: scheduler thread failed to start: {error}");
        return 1;
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            tracing::error!(error = %error, "tokio runtime build failed");
            eprintln!("error: tokio runtime build failed: {error}");
            return 1;
        }
    };
    tracing::info!(bind = %bind, "listening");
    if let Err(error) = runtime.block_on(amtracker_server::web::serve(state, bind)) {
        tracing::error!(error = %error, "server error");
        eprintln!("error: server error: {error}");
        return 1;
    }
    0
}

/// Assembles the item/pet name-resolution chain from `[catalog].source`:
/// `"wowhead"` runs the credential-free adapter alone, `"blizzard"` the
/// authenticated one alone, and `"chain"` (the default) merges Wowhead and
/// Blizzard item data, Wowhead first: a Wowhead hit answers with icon and
/// vendor price, and the Blizzard leg tops up the fields it cannot see
/// (class, subclass, slot, item level). The Blizzard leg is omitted entirely
/// (with one log line) when no Blizzard credentials are configured, so the
/// chain never burns a doomed request per lookup.
fn build_item_info(config: &TrackerConfig) -> Arc<dyn ItemInfoPort> {
    match config.catalog.source.as_str() {
        "wowhead" => Arc::new(WowheadItemInfo::from_config(config)) as Arc<dyn ItemInfoPort>,
        "blizzard" => Arc::new(BlizzardItemInfo::from_config(config)) as Arc<dyn ItemInfoPort>,
        _ => {
            let mut legs: Vec<Arc<dyn ItemInfoPort>> =
                vec![Arc::new(WowheadItemInfo::from_config(config))];
            if blizzard_credentials_present(config) {
                legs.push(Arc::new(BlizzardItemInfo::from_config(config)));
            } else {
                tracing::info!("no Blizzard credentials configured; name chain runs wowhead-only");
            }
            Arc::new(ChainedItemInfo::new(legs))
        }
    }
}

/// Whether the Blizzard item API is actually reachable with the configured
/// credentials: the shared [`TrackerConfig::blizzard_auth`] selection (the
/// same one the adapter chain uses) must name environment variables that
/// are set and non-empty right now.
fn blizzard_credentials_present(config: &TrackerConfig) -> bool {
    let env_set = |name: &str| std::env::var(name).is_ok_and(|value| !value.trim().is_empty());
    match config.blizzard_auth() {
        AuthConfig::Bearer { env } => env_set(&env),
        AuthConfig::ClientCredentials { client_id_env, client_secret_env } => {
            env_set(&client_id_env) && env_set(&client_secret_env)
        }
    }
}

/// Builds the alert dispatcher for the configured delivery; `None` is the
/// `log` delivery (events stay recorded, no outbound messages). Dispatchers
/// read their env values on every dispatch, so rotated URLs and tokens apply
/// without a restart; config loading has already guaranteed the env-var
/// NAMES are present (`validate_alerts_delivery` refuses otherwise).
fn alert_dispatcher(
    config: &amtracker_core::config::TrackerConfig,
) -> Option<Arc<dyn amtracker_core::ports::AlertDispatchPort>> {
    use amtracker_core::config::AlertDelivery;
    match config.alerts.delivery_kind() {
        AlertDelivery::Log => None,
        AlertDelivery::Discord => {
            Some(Arc::new(amtracker_infra::alert_discord::DiscordAlertDispatcher::new(
                config.alerts.webhook_env.as_deref().unwrap_or_default(),
            )))
        }
        AlertDelivery::Telegram => {
            Some(Arc::new(amtracker_infra::alert_telegram::TelegramAlertDispatcher::new(
                config.alerts.token_env.as_deref().unwrap_or_default(),
                config.alerts.chat_id_env.as_deref().unwrap_or_default(),
            )))
        }
    }
}

/// Builds the catalog service over the item-info chain. Wowhead alone never
/// fills the class column: under that source a class-less row is final, not
/// a re-fetch every enrichment window. The chain and the Blizzard source do
/// fill it, so they keep the healing trigger.
fn build_catalog(
    config: &TrackerConfig,
    store: &Arc<SqliteStore>,
    item_info: &Arc<dyn ItemInfoPort>,
    clock: &Arc<dyn amtracker_core::ports::ClockPort>,
) -> Arc<amtracker_core::services::catalog::CatalogService> {
    let catalog = amtracker_core::services::catalog::CatalogService::new(
        store.clone(),
        Arc::clone(item_info),
        Arc::clone(clock),
    );
    Arc::new(if config.catalog.source == "wowhead" {
        catalog.without_class_enrichment()
    } else {
        catalog
    })
}

/// Assembles the shared application state for `serve`: every port wiring
/// lives here so `run_serve` stays a readable startup sequence.
fn build_app_state(
    config: &amtracker_core::config::TrackerConfig,
    clock: &Arc<dyn amtracker_core::ports::ClockPort>,
    store: &Arc<SqliteStore>,
    item_info: &Arc<dyn ItemInfoPort>,
    metrics: Arc<MetricsService>,
) -> Arc<AppState> {
    // The crafting view and the database feed read the ranking's prepared
    // scans, so all three services share one opportunity service instance.
    let opportunities = Arc::new(amtracker_core::services::opportunity::OpportunityService::new(
        store.clone(),
        store.clone(),
        store.clone(),
        store.clone(),
        clock.clone(),
        config,
    ));
    let crafts = Arc::new(amtracker_core::services::craft::CraftService::new(
        opportunities.clone(),
        metrics.clone(),
        &config.crafts,
    ));
    // Hot reload of the recipe file: applied on the next /crafts view.
    let recipe_reloader =
        config.crafts.recipes_file.as_ref().map(|path| {
            Arc::new(amtracker_server::recipe_reload::RecipeReloader::new(path.clone()))
        });
    Arc::new(AppState {
        config: config.clone(),
        clock: clock.clone(),
        health: Arc::new(amtracker_core::services::health::HealthService::new(
            store.clone(),
            config.clone(),
            clock.clone(),
        )),
        search: Arc::new(amtracker_core::services::search::SearchService::new(store.clone())),
        browse: Arc::new(amtracker_core::services::snapshot_browse::SnapshotBrowseService::new(
            store.clone(),
        )),
        catalog: build_catalog(config, store, item_info, clock),
        metrics: metrics.clone(),
        opportunities: opportunities.clone(),
        watchlist: Arc::new(amtracker_core::services::watchlist::WatchlistService::new(
            store.clone(),
            clock.clone(),
        )),
        watchlist_report: Arc::new(
            amtracker_core::services::watchlist_report::WatchlistReportService::new(
                store.clone(),
                metrics.clone(),
                store.clone(),
                store.clone(),
                clock.clone(),
            ),
        ),
        sell_priority: Arc::new(amtracker_core::services::sell_priority::SellPriorityService::new(
            store.clone(),
            metrics.clone(),
            store.clone(),
            clock.clone(),
        )),
        crafts: Arc::clone(&crafts),
        recipe_reloader,
        sales: store.clone(),
        alerts: Arc::new(amtracker_core::services::alert::AlertEvaluationService::new(
            store.clone(),
            store.clone(),
            metrics.clone(),
            store.clone(),
            store.clone(),
            store.clone(),
            alert_dispatcher(config),
            clock.clone(),
            i64::try_from(config.alerts.max_data_age_secs).unwrap_or(i64::MAX),
            config.opportunities.min_samples,
        )),
        feed_export: Arc::new(DatabaseExportService::new(
            store.clone(),
            store.clone(),
            metrics,
            opportunities,
            crafts,
            store.clone(),
            clock.clone(),
            env!("CARGO_PKG_VERSION"),
        )),
        publisher: Arc::new(FileFeedPublisher::new(PathBuf::from(&config.storage.feed_dir))),
        renderer: Arc::new(FeedCodec),
        response_cache: ResponseCache::new(clock.clone()),
        cycle: Arc::new(IngestCycleService::new(
            Arc::new(BlizzardSource::new()),
            store.clone(),
            store.clone(),
            store.clone(),
            store.clone(),
            clock.clone(),
        )),
        history: store.clone(),
        snapshots: store.clone(),
        // Storage-file space accounting + reclamation (scheduler pass and
        // the `vacuum` command).
        maintenance: store.clone(),
        // One lock serializes scheduled and manual (`/api/fetch`) cycles.
        cycle_lock: Arc::new(std::sync::Mutex::new(())),
        // Dashboard-visible ingest history (bounded ring).
        recent_cycles: Arc::new(amtracker_server::web::RecentCycles::new(24)),
        // Scheduler-owned fetch timers, rendered by the dashboard's
        // "next fetch" rows and /api/schedule.
        timers: Arc::new(std::sync::Mutex::new(
            amtracker_server::scheduler::TargetTimers::default(),
        )),
    })
}

/// Opens the SQLite store (shared by every command that touches state). The
/// configured vacuum policy decides the fresh-file auto-vacuum header; on
/// existing files the pragma is inert until the maintenance conversion or a
/// manual `vacuum` run.
fn open_store(
    config: &amtracker_core::config::TrackerConfig,
    clock: Arc<dyn amtracker_core::ports::ClockPort>,
) -> Result<Arc<SqliteStore>, String> {
    let auto_vacuum = match config.storage.vacuum {
        VacuumPolicy::Incremental => AutoVacuum::Incremental,
        _ => AutoVacuum::Off,
    };
    SqliteStore::open(
        std::path::Path::new(&config.storage.database),
        std::path::Path::new(&config.storage.archive_dir),
        clock,
        auto_vacuum,
    )
    .map(Arc::new)
    .map_err(|error| error.to_string())
}

/// The alert delivery actually in effect, for the startup banner. Config
/// loading guarantees a named transport has its env-var names present
/// (`validate_alerts_delivery` refuses otherwise).
fn alert_delivery_summary(config: &amtracker_core::config::TrackerConfig) -> String {
    if !config.alerts.enabled {
        return "disabled".to_owned();
    }
    match config.alerts.delivery_kind() {
        amtracker_core::config::AlertDelivery::Log => "log".to_owned(),
        amtracker_core::config::AlertDelivery::Discord => format!(
            "discord webhook_env={}",
            config.alerts.webhook_env.as_deref().unwrap_or_default()
        ),
        amtracker_core::config::AlertDelivery::Telegram => format!(
            "telegram token_env={} chat_id_env={}",
            config.alerts.token_env.as_deref().unwrap_or_default(),
            config.alerts.chat_id_env.as_deref().unwrap_or_default()
        ),
    }
}

/// The scheduled-backup setting for the banner (mirrors the scheduler's
/// gate: both `backup_dir` and a positive `backup_secs`).
fn backup_summary(config: &amtracker_core::config::TrackerConfig) -> String {
    match config.storage.backup_dir.as_deref() {
        Some(dir) if config.storage.backup_secs > 0 => format!(
            "every {}s keep {} -> {}",
            config.storage.backup_secs,
            config.storage.backup_keep,
            dir.display()
        ),
        _ => "disabled".to_owned(),
    }
}

/// One-off export of the database feed (the carrier and its JSON twin) for
/// every configured target, or `--target` only, into `<out>/<target>/` — the
/// same files `serve` publishes. The sibling services are wired exactly as
/// `serve` wires them, so a manual export prices and ranks like the server.
fn run_export_feed(
    config: &amtracker_core::config::TrackerConfig,
    only_target: Option<&str>,
    out_dir: &std::path::Path,
) -> i32 {
    use amtracker_core::ports::FeedPublisher;

    let clock = Arc::new(SystemClock);
    let store = match open_store(config, clock.clone()) {
        Ok(store) => store,
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    let metrics =
        Arc::new(MetricsService::new(store.clone(), store.clone(), store.clone(), clock.clone()));
    let opportunities = Arc::new(amtracker_core::services::opportunity::OpportunityService::new(
        store.clone(),
        store.clone(),
        store.clone(),
        store.clone(),
        clock.clone(),
        config,
    ));
    let crafts = Arc::new(amtracker_core::services::craft::CraftService::new(
        opportunities.clone(),
        metrics.clone(),
        &config.crafts,
    ));
    let export = DatabaseExportService::new(
        store.clone(),
        store.clone(),
        metrics,
        opportunities,
        crafts,
        store,
        clock,
        env!("CARGO_PKG_VERSION"),
    );
    let publisher = FileFeedPublisher::new(out_dir.to_path_buf());
    let codec = FeedCodec;

    let mut failures = 0u32;
    for target in &config.targets {
        if let Some(wanted) = only_target {
            if target.id.as_str() != wanted {
                continue;
            }
        }
        let options =
            ExportOptions { spans: config.metrics.spans.clone(), reagents: config.export.reagents };
        match export.build(target, &options) {
            Ok(snapshot) => {
                for format in [
                    amtracker_core::domain::FeedFormat::Lua,
                    amtracker_core::domain::FeedFormat::Json,
                ] {
                    match codec.render(&snapshot, format) {
                        Ok(bytes) => {
                            if let Err(error) = publisher.publish(&target.id, format, &bytes) {
                                failures += 1;
                                tracing::error!(
                                    target = %target.id.0,
                                    format = ?format,
                                    error = %error,
                                    "feed publish failed"
                                );
                            }
                        }
                        Err(error) => {
                            failures += 1;
                            tracing::error!(
                                target = %target.id.0,
                                format = ?format,
                                error = %error,
                                "feed render failed"
                            );
                        }
                    }
                }
                tracing::info!(
                    target = %target.id.0,
                    entries = snapshot.entries.len(),
                    generated_at = snapshot.generated_at,
                    "feed exported"
                );
            }
            Err(error) => {
                failures += 1;
                tracing::error!(target = %target.id.0, error = %error, "feed export failed");
            }
        }
    }
    tracing::info!(out = %out_dir.display(), "feeds written");
    if failures > 0 {
        eprintln!("error: {failures} export(s) failed");
        return 1;
    }
    0
}

impl From<MarketArg> for MarketPlacement {
    fn from(arg: MarketArg) -> Self {
        Self { slot: arg.slot, target: arg.target }
    }
}

/// Install or update the `AuctiMogger` Database addon from a running tracker
/// (`addon/SPEC.md`, section 6.7). Needs no config and no store: the tracker
/// is read over HTTP and the game's addons folder is written. A file is
/// replaced only when it differs; a market replaces its slot only after its
/// carrier passed verification; a dry run writes nothing. Exit status 0 only
/// when nothing failed.
fn run_addon_sync(
    url: &str,
    addons_dir: &Path,
    placements: Vec<MarketPlacement>,
    sync_addon: bool,
    sync_markets: bool,
    dry_run: bool,
    timeout_secs: u64,
) -> i32 {
    use amtracker_core::services::addon_sync::{
        AddonSyncService,
        SyncOptions,
    };

    // The game's own folder is never created: a mistyped path must not grow
    // an AddOns tree of its own. Only the addon's folder below it is.
    if !addons_dir.is_dir() {
        eprintln!(
            "error: --addons-dir '{}' is not a directory (the folder that holds Interface/AddOns is one level too high)",
            addons_dir.display()
        );
        return 1;
    }
    let remote = match amtracker_infra::addon_sync::HttpTrackerAddon::new(
        url,
        Duration::from_secs(timeout_secs),
    ) {
        Ok(remote) => remote,
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    let folder = amtracker_infra::addon_sync::AddonFolder::new(addons_dir.join(ADDON_NAME));
    let service = AddonSyncService::new(Arc::new(remote), Arc::new(folder), Arc::new(SystemClock));
    let options = SyncOptions { placements, sync_addon, sync_markets, dry_run };
    let report = match service.run(&options) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    print_sync_report(&report, url, dry_run);
    i32::from(!report.is_clean())
}

/// The sync's table: what was written, what each slot holds and its age, then
/// every failure on stderr.
fn print_sync_report(
    report: &amtracker_core::services::addon_sync::SyncReport,
    url: &str,
    dry_run: bool,
) {
    use amtracker_core::services::addon_sync::{
        format_age,
        ChangeKind,
    };

    let wrote = if dry_run { "to write" } else { "wrote" };
    let written = if dry_run { "to write" } else { "written" };
    if report.addon_skipped {
        println!("addon files: skipped (--no-addon)");
    } else if let Some(manifest) = &report.manifest {
        println!(
            "{} {} (feed v{}): {} file(s) from {url} - {} {}, {} unchanged",
            manifest.addon,
            manifest.version,
            manifest.feed_version,
            manifest.files.len(),
            report.addon_count(ChangeKind::Written) + report.addon_count(ChangeKind::WouldWrite),
            written,
            report.addon_count(ChangeKind::Unchanged)
        );
    }
    for file in &report.addon {
        if matches!(file.change.kind(), ChangeKind::Written | ChangeKind::WouldWrite) {
            println!("  {wrote} {} ({} bytes)", file.path, thousands(file.bytes));
        }
    }
    if report.markets_skipped {
        println!("markets: skipped (--no-markets)");
    } else {
        println!(
            "markets: {} {}, {} unchanged",
            report.market_count(ChangeKind::Written) + report.market_count(ChangeKind::WouldWrite),
            written,
            report.market_count(ChangeKind::Unchanged)
        );
        if !report.markets.is_empty() {
            println!("  {:>4}  {:<28} {:>12}  {:>5}", "slot", "target", "bytes", "age");
        }
        for market in &report.markets {
            println!(
                "  {:>4}  {:<28} {:>12}  {:>5}",
                market.slot,
                market.target,
                thousands(market.bytes),
                market.age_seconds.map_or_else(|| "-".to_owned(), format_age)
            );
        }
    }
    for failure in report.failures() {
        eprintln!("error: {failure}");
    }
    if dry_run {
        println!("dry run: nothing was written.");
    } else if report.is_clean() {
        println!("done - /reload in game loads the new market files.");
    } else {
        eprintln!("addon-sync finished with failures; every file that failed is as it was.");
    }
}

/// `1234567` as `1,234,567`.
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn run_metrics(
    config: &amtracker_core::config::TrackerConfig,
    target_id: &str,
    item_id: i64,
    span_name: &str,
    category_name: &str,
) -> i32 {
    let Some(span) = amtracker_core::domain::Span::parse(span_name) else {
        eprintln!("error: unknown span '{span_name}' (expected d1|d7|d14|d30)");
        return 1;
    };
    let Some(category) = amtracker_core::domain::Category::parse(category_name) else {
        eprintln!("error: unknown category '{category_name}' (expected item|commodity|pet)");
        return 1;
    };
    if !config.metrics.spans.contains(&span) {
        eprintln!("error: span {} is not enabled in the config", span.name());
        return 1;
    }
    let Some(target) = config.targets.iter().find(|t| t.id.as_str() == target_id) else {
        eprintln!("error: unknown target '{target_id}'");
        return 1;
    };
    let clock = Arc::new(SystemClock);
    let store = match open_store(config, clock.clone()) {
        Ok(store) => store,
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    let metrics = amtracker_core::services::metrics::MetricsService::new(
        store.clone(),
        store.clone(),
        store.clone(),
        clock,
    );
    let item = amtracker_core::domain::ItemRef::Item { item_id };
    match metrics.block(&target.id, &item, category, span) {
        Ok(Some(block)) => {
            println!(
                "{} {} {} span {} : n={} median={} min={} p05={} p25={} p75={} p95={} max={} mad={} vwap={} qty={} sale_rate={}",
                target_id,
                item_id,
                category.as_str(),
                span.name(),
                block.n,
                block.median,
                block.min,
                block.p05,
                block.p25,
                block.p75,
                block.p95,
                block.max,
                block.mad,
                block.vwap,
                block.qty_sum,
                block
                    .sale_rate
                    .map_or_else(|| "n/a".into(), |rate| format!("{rate:.3}")),
            );
            0
        }
        Ok(None) => {
            eprintln!("no data for item {item_id} in the {} window", span.name());
            1
        }
        Err(error) => {
            tracing::error!(error = %error, "metrics query failed");
            1
        }
    }
}

/// Runs one ingestion cycle per target/kind and exits. Analysis-only by
/// design: unlike the serve loop (and `/api/fetch`), no feed is published,
/// no retention prune runs, and no ranking scan is refreshed — the next
/// `serve` cycle picks all of that up. Documented in the README.
fn run_fetch(config: &amtracker_core::config::TrackerConfig, only_target: Option<&str>) -> i32 {
    // A `--target` naming nothing must fail loudly, as `/api/fetch` does — a
    // silent success reads as "fetched, nothing new".
    if let Some(wanted) = only_target {
        if config.find_target(wanted).is_none() {
            let configured: Vec<&str> = config.targets.iter().map(|t| t.id.as_str()).collect();
            tracing::error!(target = wanted, "fetch: unknown target");
            eprintln!("error: unknown target '{wanted}' (configured: {})", configured.join(", "));
            return 1;
        }
    }
    let clock: Arc<dyn amtracker_core::ports::ClockPort> = Arc::new(SystemClock);
    let store = match open_store(config, clock.clone()) {
        Ok(store) => store,
        Err(error) => {
            tracing::error!(error = %error, "store open failed");
            eprintln!("error: {error}");
            return 1;
        }
    };
    let cycle = IngestCycleService::new(
        Arc::new(BlizzardSource::new()),
        store.clone(),
        store.clone(),
        store.clone(),
        store,
        clock,
    );

    let mut failures = 0u32;
    for target in &config.targets {
        if let Some(wanted) = only_target {
            if target.id.as_str() != wanted {
                continue;
            }
        }
        for kind in [PayloadKind::Commodities, PayloadKind::Auctions] {
            match cycle.run_cycle(target, kind) {
                Ok(report) => tracing::info!(
                    target = %report.target.0,
                    kind = kind.as_str(),
                    outcome = ?report.outcome,
                    entries = report.entries,
                    dropped = report.dropped,
                    folds = report.items_folded,
                    snapshot = ?report.snapshot_id,
                    "ingest cycle complete"
                ),
                Err(error) => {
                    failures += 1;
                    tracing::error!(
                        target = %target.id.0,
                        kind = kind.as_str(),
                        error = %error,
                        "ingest cycle failed"
                    );
                }
            }
        }
    }
    if failures > 0 {
        eprintln!("error: {failures} cycle(s) failed");
        return 1;
    }
    0
}
