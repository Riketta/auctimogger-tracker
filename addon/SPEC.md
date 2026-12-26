# SPEC — AuctiMogger Database

Status: **in progress**. All eight batches are implemented: the domain types,
the record codec, the carrier and JSON-twin renderers, the golden fixtures,
the tracker side that feeds them — the export service, publication and
the v4 routes, feed v3 being gone — the addon's core, its tooltip, the
`/amdb` command and the options panel, the tracker's addon bundle with
the `addon-sync` command, the sniper reading the database through its
`MarketDatabasePort`, and the sniper's own tooltip removed (§8). The
reagents subsystem (§7.12) — a recipe's reagents priced at the latest p05 —
is implemented: the tracker's `names` and `recipes` feed sections (batch 9)
and the addon island (batch 10); the docs and the in-game pass (batch 11)
remain, as does the in-game validation of §10, the owner's; the tooltip's
column of frames (batch 12), a section standing alone (batch 13) and the
crates as the second contributor (batch 14) are implemented and wait for the
same pass. This file is the single
source of truth for the AuctiMogger Database addon and for the tracker feed
(v4) it consumes. When this file and the code disagree, the code wins — fix
the doc in the same change.

Scope: everything under `addon/` plus the tracker-side feed export, publication
and sync command. The sniper addon (`Riketta/AuctiMogger`) has its own SPEC; §8
lists the changes made there.

## Contents

1. [Purpose](#1-purpose)
2. [Decisions](#2-decisions)
3. [Vocabulary](#3-vocabulary)
4. [System overview](#4-system-overview)
5. [Data contract (feed v4)](#5-data-contract-feed-v4)
6. [Tracker implementation](#6-tracker-implementation)
7. [Addon implementation](#7-addon-implementation)
8. [Sniper migration](#8-sniper-migration)
9. [Quality gates](#9-quality-gates)
10. [Test plan](#10-test-plan)
11. [Batches and steps](#11-batches-and-steps)
12. [Risks and mitigations](#12-risks-and-mitigations)
13. [Known limitations and later work](#13-known-limitations-and-later-work)
14. [Appendix A — research evidence](#appendix-a--research-evidence)
15. [Appendix B — extraction inventory](#appendix-b--extraction-inventory)
16. [Appendix C — references](#appendix-c--references)

## 1. Purpose

AuctiMogger Database is an in-game World of Warcraft addon, owned by this
repository, that turns the tracker's market data into **detailed item
tooltips** and exposes the same data through a **public query API**.

Goals:

- Every item tooltip (bags, bank, mail, chat links, auction house rows) shows
  what the item is worth, what it costs right now, how reliably it sells and
  whether it is a deal — the numbers the web UI already computes.
- One store serves the tooltip, the sniper addon and any third-party addon.
- The tracker repository owns the whole contract: encoder, decoder, tooltip,
  tests. One CI proves both sides agree.

Non-goals:

- Buying, sniping or any auction-house query. The addon never calls
  `C_AuctionHouse`, so it uses no search budget and touches nothing protected.
- Recording live observations (the sniper keeps its live tail).
- Reloading data without a `/reload`.

## 2. Decisions

Locked with the project owner; do not reopen without a new decision.

| # | Decision | Why |
|---|---|---|
| 1 | The addon lives at `addon/AuctiMoggerDatabase/` in this repo, titled "AuctiMogger Database". The `AuctiMoggerTracker` carrier addon is retired. | Contract, codec and reader ship from one repo. |
| 2 | The sniper repository is changed in the same effort (§8). | It is the only consumer of the old feed. |
| 3 | The sniper's dependency is **optional** (`## OptionalDeps`). | The sniper still works on its own live evidence without the database. |
| 4 | Records are **packed** into printable strings, not Lua tables. | Verbose tables cost 42 MB per market today (Appendix A); packed is about 2 MB. Loading several markets together is only viable packed. |
| 5 | **One data file per market.** The addon has six slots; any subset loads. The primary market is bound per character; the others show as cross-market lines. | Markets are independent; the owner runs three. |
| 6 | The tooltip is an **attached frame of our own**, TSM's design. The game's tooltip is never modified. (OribosExchange embeds its lines in the game's tooltip through LibExtraTip — Appendix C — a way the owner considered and left.) | Keeps the game tooltip clean and avoids the re-entrancy hazard of inline rendering. |
| 7 | Target clients: **Forever (interface 16001) and retail**, both tooltip hook paths. | Owner runs Forever; retail stays compatible. |
| 8 | Every optional line can be switched off; presets `basic` and `standard`. | "Keep the tooltip clear if the user wants just basic auction info." |
| 9 | **Feed v3 is removed now**, with no compatibility period. | No real users exist. |
| 10 | **Reagents are an isolated subsystem** — `Core/reagents/`, one adapter, one composition line — behind ports the core defines (§7.12); it can be switched off, deleted, or have its sources swapped without touching the tooltip. | The owner asked for exactly that; the recipe-tooltip parser is a heuristic tied to one client's text. |
| 11 | Two additive carrier sections, `names` and `recipes` (§5.12, §5.13); the contract version stays 4. | A current addon loads the file unchanged (the guard line) and ignores the sections. |
| 12 | Per reagent the **latest p05 only** — `live.p05`, else `d1.p05`, else `d7.p05` — and the sum is labelled `p05 cost`: a sniping floor, never a crafting cost. | p05 is a percentile over listings, not depth; the crafting cost stays the tracker's own (`craft.cost`). |
| 13 | Names resolve from the feed's `names` section first; an in-game `GetItemInfo` index over the market's ids is the fallback. | Deterministic where the catalog knows the item; the client's own cache covers the rest. |
| 14 | Full reagent block on Shift, one summary line in the standard level; line key `reagents`; the tooltip parser has its own switch, `reagentsTooltip`. | The owner's choice: the standard panel stays short, and the heuristic can be switched off alone. |
| 15 | No addon command for a profession-window scan; the recipe book is written by hand, helped by a `/run` snippet (README). | A scan is a one-time authoring aid, not a feature. |
| 16 | The tooltip is a **column**: the primary frame and one frame per contributor's section, in registration order, which is the order of priority; the sections stack under the primary, above it near the screen's bottom, and the farthest is left out when neither fits; a section stands alone under the header when the market has no record. (Batches 12–13.) | A second contributor without the primary growing; the owner's choices in planning it. |
| 17 | **Crates are a second island** behind the same contributor port, sharing the name resolver chain (`Core/feed_names.lua`, `Adapters/item_index.lua`): each bundle at `qty × p05`, the cheapest over the priced ones, no profit — the filled crate binds. Line key `crates`. | Contributors come and go without touching the tooltip; p05 is the house floor, so no listing's depth is promised. |

## 3. Vocabulary

- **Tracker** — `auctimogger-tracker`, the Rust server in this repository.
- **Market** — one tracker target: one auction house (or connected realm).
  One market produces exactly one data file.
- **Carrier** — the generated Lua data file for one market.
- **Slot** — one of `Market1.lua` … `Market6.lua` in the addon folder. A
  carrier is installed by copying it over a slot.
- **Record** — the packed string holding every statistic of one identity in one
  market category.
- **Primary market** — the market whose numbers the tooltip shows; the others
  appear as cross-market lines.
- **Reference value** — what an item is worth: the 14-day sold median when
  enough priced units sold, else the 7-day listing value.
- **bp** — basis points: a fraction stored as an integer, `round(x × 10000)`.
- **Reagent source** — a port implementation that answers the reagents of an
  item: the recipe book shipped in the feed, or the recipe tooltip's text.
- **Name resolver** — a port implementation that turns an item's display name
  into an item id: the feed's `names` section, or the client's item cache.
- **Contributor** — the object the tooltip adapter asks for rows it appends
  to its own; the reagents subsystem is the only one.

## 4. System overview

```
tracker (Rust)                                        game client
+---------------------------------------------+       +----------------------------------------------+
| prepared scans, metric blocks, crafts       |       | AuctiMoggerDatabase (addon)                  |
|   +-- DatabaseExportService                 |       |   Market1.lua ... Market6.lua  (slots)       |
|        +-- DatabaseCodec                    |       |     +-- market store (packed strings)        |
|              +-- feed.lua      (packed)     | copy  |          +-- tooltip   (own attached frame)  |
|              +-- feed.json     (decoded)    | ----> |          +-- AuctiMoggerDatabase  (API)      |
| scheduler: refresh scans, then publish      |  or   |                +-- AuctiMogger  (sniper)     |
|                                             | addon |                                              |
+---------------------------------------------+ -sync +----------------------------------------------+
```

- The scheduler publishes each market's `feed.lua` and `feed.json` after
  successful ingest cycles, throttled by `[server].feed_publish_secs`.
- The carrier reaches the client by file copy or by
  `auctimogger-tracker addon-sync` (§6.7). A `/reload` loads it.
- The addon decodes one record per lookup. Nothing is persisted in
  SavedVariables except settings.
- The reagents subsystem (§7.12) reads two additive carrier sections — `names`
  and `recipes` — and the recipe tooltip's own text, and contributes rows to
  the tooltip through one seam; nothing else in the addon knows it exists.

## 5. Data contract (feed v4)

### 5.1 Files

Per target, under `[storage].feed_dir` (unchanged config key, unchanged paths):

| File | Content | Content type |
|---|---|---|
| `<feed_dir>/<target>/feed.lua` | Carrier: market header + packed records | `text/x-lua` |
| `<feed_dir>/<target>/feed.json` | Decoded twin of the same data | `application/json` |

`feed.json` is the debugging lens for the opaque carrier and the oracle of the
cross-language test. Served at `GET /feed.lua?target=` and
`GET /api/feed.json?target=` as today. `/feed-slim.lua` is removed.

### 5.2 Carrier file

```lua
-- AuctiMogger Database market file - GENERATED by auctimogger-tracker 0.1.0. Do not hand-edit.
-- Install: copy over a slot of the AuctiMoggerDatabase addon (Market1.lua .. Market6.lua), then /reload.
local _, A = ...
local m = A.BeginMarket({
    version = 4,
    trackerVersion = "0.1.0",
    target = "forever-eu-pvp-alliance",
    flavor = "forever",
    region = "eu",
    rulesetId = 1,
    houseId = 111,
    generatedAt = 1795559034,
    auctionsAt = 1795558000,
    commoditiesAt = 1795556000,
})
m.items[194784] = "0Az9Qm..."
m.commodities[191460] = "1Bz..."
m.pets[2546] = "7Q..."
m.names = m.names or {}            -- guard: an addon built before the section ignores it
m.names[25] = "Vanish"
m.names[2589] = "Linen Cloth"
m.recipes = m.recipes or {}
m.recipes[14048] = "14047:5"    -- crafted item: reagent:qty, ...; *makes when it is not 1
A.EndMarket()
```

Rules:

- The file is pure ASCII. Record strings use only the alphabet of §5.4, so
  no escaping is ever needed. Names use the header strings' escaper.
- One record per line, in fixed order: `items` (ascending id), then
  `commodities` (ascending id), then `pets` (ascending species id).
- After the records, two optional sections (§5.12, §5.13): `names`, then
  `recipes`, each opened by its guard line (`m.names = m.names or {}`) so the
  carrier still loads in an addon built before the section existed, one
  entry per line in ascending key order. A section without entries renders
  nothing at all — not even its guard line — so a market without reagents
  data produces the carrier of before the sections, byte for byte.
- `...` is the client's standard addon argument pair; the addon's namespace
  table is the second value. Specs load a carrier with
  `loadfile(path)("AuctiMoggerDatabase", namespace)`.
- The tracker renders a given snapshot byte-for-byte identically every time.

Market header fields:

| Field | Type | Required | Meaning |
|---|---|---|---|
| `version` | integer | yes | Contract version; only `4` is accepted. |
| `trackerVersion` | string | yes | Tracker version that generated the file (diagnostics). |
| `target` | string | yes | Tracker target id — the market's key. It must match `[a-z0-9][a-z0-9._-]*`, the tracker's own id grammar; anything else is a malformed header. |
| `flavor` | string | no | Catalog flavor: `forever` or `retail`. |
| `region` | string | no | API region slug. |
| `rulesetId` | integer | no | Forever ruleset id. |
| `houseId` | integer | no | Forever auction house id. |
| `connectedRealmId` | integer | no | Connected realm id (retail targets). |
| `generatedAt` | integer | yes | Newest source `Last-Modified` across payload kinds, else publish time. The market's freshness stamp. |
| `auctionsAt` | integer | no | Fetch time of the newest auctions snapshot. |
| `commoditiesAt` | integer | no | Fetch time of the newest commodities snapshot. |

### 5.3 Identity and keys

- `items[itemID]` — plain items traded in the item auction house.
- `commodities[itemID]` — stackables traded in the commodity auction house.
- `pets[speciesID]` — all variants of a battle-pet species pooled, as in v3.
- The same item id may exist in both `items` and `commodities`: they are
  separate evidence pools.
- Lookup order when no category is given: `items`, then `commodities`.
  Today's feed has no id in both tables; callers that care pass a category.

### 5.4 Packing primitives

- **Byte stream:** every field is an unsigned LEB128 varint (7 bits per byte,
  low group first, continuation bit `0x80`).
- **Signed values:** zigzag (`0, -1, 1, -2, 2 …`) as a varint.
- **Text:** the byte stream is read as a big-endian bit string and cut into
  6-bit symbols; the last symbol is zero-padded on the right. Each symbol maps
  to one character of
  `ALPHABET = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz+."`
  (index 0–63). The alphabet contains no quote, backslash, bracket, space or
  control character.
- **End of record:** after the last field at most 4 bits remain — a byte stream
  is padded with 0, 2 or 4 zero bits — and they are all zero. Anything else is a
  malformed record.
- **Integers:** every value is below 2^53 in magnitude, signed or not, so Lua
  5.1 doubles hold it exactly. A zigzag code is up to `2^54 − 2`: a decoder
  keeps the sign bit apart and accumulates `floor(code / 2)` as the magnitude,
  so no intermediate exceeds 2^53. That accumulated magnitude is not yet the
  value: a code with the sign bit set decodes to `−(magnitude + 1)` — codes
  `1, 3, 5` are `−1, −2, −3` — never to `−magnitude`.

The Rust decoder (`crates/infra/src/record.rs`) is the reference; the addon's
Lua decoder refuses exactly the same things:

| Malformed when |
|---|---|
| A character is not in `ALPHABET`. |
| A varint is longer than 10 bytes, or not minimal (a trailing zero group, as in `80 00`). |
| An integer is `2^53` or more in magnitude. |
| The padding is more than 4 bits or not all zero. |
| A flag word sets a bit with no meaning, or `qtySum` or `p05` is set without `listed`. |
| An `evidence` or `position` group is announced in `flags` with a flag word of zero: the encoder leaves such a group out. |
| `supplyDays`, `lowRank30d` or `daysSinceListed` is above 65535; `rank`, `scoreBp` or `discountBp` is above `2^32 − 1`; the `lows` count is above 30. |
| No span is present, or bytes follow the last field. |

Every text the decoder accepts re-encodes to exactly the same text, which is
how the two decoders are held equal.

### 5.5 Record layout

```
flags      varint   group presence: 0x01 live   0x02 value   0x04 evidence
                                 0x08 position 0x10 vendor  0x20 craft  0x40 deal
spans      varint   span presence:  0x01 d1  0x02 d7  0x04 d14  0x08 d30

per present span, in order d1, d7, d14, d30:
  sflags  varint   0x01 saleRate  0x02 saleRate180d  0x04 daysSinceLastSale
                   0x08 closuresSinceLastSale  0x10 qtySold
  n, min, p05, p25, median, p75, p95, max, mad, vwap, qtySum, listingCount
  [saleRate bp] [saleRate180d bp] [daysSinceLastSale] [closuresSinceLastSale] [qtySold]

live:
  lflags  varint   0x01 listed  0x02 qtySum  0x04 seenToday  0x08 daysSinceListed
                   0x10 p05
  [floor] [floorQty] [listed]      [qtySum] [p05]      [seenFloor] [seenQty] [daysSinceListed]

value:
  vflags  varint   0x01 soldMedian14  0x02 trendBp
  [value7] [soldMedian14] [samples7] [trendBp zigzag]

evidence:
  eflags  varint   0x01 soldCount  0x02 expiredCount  0x04 supplyDays
  [soldCount] [expiredCount] [supplyDays]

position:
  pflags  varint   0x01 low30  0x02 lowRank30d  0x04 lows
  [low30] [lowRank30d bp] [lowsCount] [lowsCount bytes]

vendor:     [vendorPrice]

craft:      [craftCost] [profit zigzag] [expectedProfit zigzag]

deal:       [rank] [scoreBp] [discountBp]
```

The span block carries exactly the seventeen v3 fields, so the sniper's math is
unchanged. A record exists only when it has at least one span.

Brackets mark a field that is written when its flag is set; the other fields
of a present group are always written. Three flags cover more than one field,
or depend on another:

- `listed` writes `floor`, `floorQty` and `listed` together. An item seen today
  and already gone has a `live` group without it, and then has no floor.
- `qtySum` and `p05` describe that listing summary, so they are only written
  inside a `listed` group, `qtySum` first. An orphan of either is refused, the
  `qtySum` bit named first.
- `seenToday` writes `seenFloor` and `seenQty` together.
- `daysSinceListed` stands on its own. An item last listed days ago, and
  neither listed nor seen today, has a `live` group that holds nothing but it.

### 5.6 Field definitions

Every field is copper or a count unless stated. "Optional" means absent when
the tracker has no evidence — never zero.

| Group | Field | Source in the tracker | Meaning |
|---|---|---|---|
| spans | `n` … `listingCount`, `saleRate`, `saleRate180d`, `daysSinceLastSale`, `closuresSinceLastSale`, `qtySold` | metric blocks | The v3 span block. Rates in bp. |
| live | `floor` | newest snapshot | Cheapest unit price listed right now. |
| live | `floorQty` | newest snapshot | Quantity listed at exactly that price. |
| live | `listed` | newest snapshot | Listings of the item in the snapshot. |
| live | `qtySum` | newest snapshot | Total quantity listed. |
| live | `p05` | newest snapshot (`snapshot_item_floor`) | 5th percentile of the unit prices listed in the snapshot, one sample per listing, nearest rank — the span blocks' own estimator, so the live figure and a span over the same listings agree. With ≤ 20 listings it is the floor. |
| live | `seenFloor`, `seenQty` | prepared scan | Today's cheapest listing that is no longer listed (bought or cancelled). |
| live | `daysSinceListed` | prepared scan (hour fold) | Whole UTC days since the item was last seen listed: 0 when the newest snapshot lists it or the fold lists it today, else `today −` the newest day the fold lists it on, inside the 30-day low window. `u16`. |
| value | `value7` | prepared scan | Quantity-weighted 7-day median listing price. Present only when > 0. |
| value | `soldMedian14` | prepared scan | 14-day quantity-weighted median of sold prices. Present only once ≥ 3 priced units sold. |
| value | `samples7` | prepared scan | Unique listings behind `value7`. |
| value | `trendBp` | prepared scan | Today's listing median against the previous six days, in bp (signed). |
| evidence | `soldCount` | prepared scan | Listings credited sold in 14 days. |
| evidence | `expiredCount` | prepared scan | Credit-eligible closes that ran out unsold in 14 days. |
| evidence | `supplyDays` | prepared scan | Listed quantity ÷ units sold per day. Saturates at 65535 (shown as ∞). |
| position | `low30` | prepared scan | Lowest ask of the previous 30 days. |
| position | `lowRank30d` | prepared scan | Share of those 30 days whose lowest ask sat above the live floor, in bp. Needs a live floor and ≥ 5 days of history. |
| position | `lows` | prepared scan | The previous 30 days' lowest asks, oldest first. Each day is `clamp(round(low × 128 ÷ reference), 0, 255)`. Sparkline only. |
| vendor | `vendorPrice` | item catalog | Vendor sell price. |
| craft | `craftCost` | craft service | Reagent cost per make. |
| craft | `profit` | craft service | Output value − house cut − cost, per make (signed). |
| craft | `expectedProfit` | craft service | Profit × sale rate, rounded (signed). |
| deal | `rank` | opportunities | 1-based rank by score among the category's live deals. |
| deal | `scoreBp` | opportunities | The ranking score, in bp. |
| deal | `discountBp` | opportunities | `1 − floor ÷ reference`, in bp. |

Rules the encoder guarantees:

- The `value` group exists only with a `value7` above zero, and always carries
  `samples7`; `soldMedian14` and `trendBp` ride along when known.
- The `position` group is present only when the `value` group is (the sparkline
  needs a reference) and the item has at least one daily low.
- The `craft` group attaches to the output's record in the category the craft
  was priced in, taking the ranked recipe with the highest expected profit.
- The `deal` group attaches only to ranked live deals.
- The `live` group exists when anything of it is known: a listing, a sighting, or
  the date of the last listing. `daysSinceListed` is dated against the export's
  own `today`, so the hour-old low context cannot be a day off after midnight.
- A pet species pooled from several variants exports spans only (no other
  group). A species with a single variant gets full groups.
- The record encoder never fails and never wraps. A negative value in an
  unsigned field (a tracker bug, never real data) is written as 0; a value
  above `2^53 − 1`, and a signed value beyond `±(2^53 − 1)`, saturates there. A
  non-finite rate is left absent rather than written as a zero rate.
- `daysSinceListed`, `supplyDays` and `lowRank30d` are `u16` on both sides; `rank`,
  `scoreBp` and `discountBp` are `u32`.

### 5.7 Absence semantics

Absent and zero are different for every optional field:

- `live` absent — the item is not listed and was not seen today.
- `live` present without `listed` — seen today, already gone.
- `daysSinceListed` absent — no hour-fold row for the identity inside the low
  window (a fresh fold, or nothing listed for 30 days). `0` — listed now, or
  seen today.
- `p05` absent — the item is not listed, or the tracker's snapshot summary
  predates the column (every floor row right after that upgrade, until the
  snapshot's rows are rebuilt on first read).
- `soldCount` absent — no credit-eligible evidence. `soldCount = 0` — evidence
  exists and nothing sold.
- `supplyDays` absent — no sold evidence, or nothing sold: such stock never
  clears and is shown as ∞. `65535` — at least 65535 days of stock, also shown
  as ∞.
- `daysSinceLastSale` absent — the ledger never credited a sale.
- `lowRank30d` absent — fewer than 5 days of history or no live floor.
- The decoder returns `nil`, never `false` or `0`, for an absent field.

### 5.8 Values derived by the decoder

These are computed identically in Lua so the tooltip and the API agree:

| Derived | Rule |
|---|---|
| `reference()` | `soldMedian14` if > 0, else `value7` if > 0, else the first of d7, d14, d30, d1 `median` that is > 0. |
| `valueSource()` | `sold`, `listed`, or the span name used by `reference()`. |
| `saleRate14()` | First of d1, d7 `saleRate`. |
| `saleRate180d()` | First of d1, d7, d14, d30 `saleRate180d`. |
| `daysSinceLastSale()`, `closuresSinceLastSale()` | First present across d1, d7, d14, d30. |
| `soldPerDay()` | d14 `qtySold` ÷ 14, else d7 ÷ 7, else d1. |
| `atVendorFloor()` | `vendorPrice` present and `floor ≤ vendorPrice`. |
| Supply is unbounded | `supplyDays` absent while `soldCount` is present and 0. |

### 5.9 Validation rules

Applied by the addon when a carrier registers:

| Condition | Result |
|---|---|
| `version` missing or ≠ 4 | Market rejected; reported in chat and `/amdb status`. |
| Required header field missing or malformed, or `target` outside the tracker's id grammar | Market rejected, reported. An optional field of the wrong type is dropped instead. |
| `generatedAt` more than 5 minutes in the future | Market rejected (diverged generator), reported. |
| `generatedAt` older than 24 hours | Market **kept and flagged stale**: tooltips render with a red age badge; `GetSpans` answers `nil`, so a caller that values on spans gets no stale evidence. (The sniper reads `GetMarketInfo` and applies its own ceiling, §8.) |
| Same `target` already registered from another slot | The later slot replaces the earlier one, keeps its own (later) slot number and moves to the end of the slot order; reported as a warning. |
| A record fails to decode | That record is dropped and counted; the market stays. Reported once per market at login. |
| A `names` entry whose key is not a positive integer or whose value is not a non-empty string free of control characters; a `recipes` entry whose key is not a positive integer or whose text is not `id:qty` pairs (positive ids, qty ≥ 1, no empty pair) with an optional `*makes` (≥ 1), or a reagent listed twice | That entry is dropped; the market stays and the rest of both sections load. Counted apart from the records (`market.droppedSections`) and reported once per market at login: `N name(s), M recipe(s) dropped (malformed sections)`. |
| Slot file is a placeholder or fails to compile | Nothing registers; a slot that fails to compile shows the client's own load error. |
| Slot file is a version 3 carrier (a plain `AuctiMoggerTrackerFeed` table, left by an older tracker) | Nothing registers, and nothing is recorded while it loads: it calls no loader. `bootstrap.lua` reports it once at its own load, in bad — update the tracker and download the market again (§7.4, §7.11). |

Every commit takes the next slot number in load order, a rejected one included,
so the numbers match `Market1.lua` … `Market6.lua`. A rejected market is
remembered for `/amdb status`. A commit's reports are recorded while the slot
files load and printed once at login.

Stale data is shown rather than hidden on purpose: a tooltip saying "2 days
old" is more useful than an empty one, and the age is always visible.

### 5.10 JSON twin

```json
{
  "version": 4,
  "trackerVersion": "0.1.0",
  "target": "forever-eu-pvp-alliance",
  "market": { "region": "eu", "rulesetId": 1, "houseId": 111, "flavor": "forever" },
  "generatedAt": 1795559034,
  "auctionsAt": 1795558000,
  "commoditiesAt": 1795556000,
  "items": [
    {
      "itemID": 194784,
      "category": "commodity",
      "spans": { "d1": { "n": 58, "min": 575, "...": "..." } },
      "live": { "floor": 3805000, "floorQty": 214, "listed": 618, "qtySum": 1234, "p05": 3820000, "daysSinceListed": 0 },
      "value7": 4123500,
      "soldMedian14": 4021000,
      "samples7": 214,
      "trendBp": -300,
      "soldCount": 34, "expiredCount": 60, "supplyDays": 39,
      "low30": 3500000, "lowRank30d": 8000, "lows": [128, 130, 127],
      "vendorPrice": 125000,
      "craft": { "cost": 21000000, "profit": 19000000, "expectedProfit": 6840000 },
      "deal": { "rank": 12, "scoreBp": 7100, "discountBp": 3800 }
    }
  ]
}
```

Pets use `"kind": "pet", "speciesID": 2546` instead of `itemID`. Absent groups
are `null`; absent scalars are omitted. The two sections of §5.12 and §5.13
follow `pets` as top-level keys: `"names": { "25": "Vanish" }` (keys
ascending, decimal strings) and `"recipes": [ { "itemID": 14048, "makes": 1,
"reagents": [ { "itemID": 14047, "qty": 5 } ] } ]` (ascending `itemID`);
`{}` and `[]` when there are none.

The twin is rendered from the decoded records, so it shows exactly what a
decoder reads: a rate the ranking computes as `34 / 94` appears as `0.3617`. A
record seen today and gone has `"live": { "seenFloor": …, "seenQty": … }` and
no floor; one last listed days ago has `"live": { "daysSinceListed": 3 }`;
one listed from a summary that predates `p05` has `floor`, `floorQty` and
`listed` and no `p05`. Keys come in the order shown above (top level, market,
entry, span block `n` … `qtySold`, live, craft, deal), and span blocks as `d1`, `d7`,
`d14`, `d30`. The file is pretty-printed with two-space indentation and no
trailing newline.

### 5.11 Golden fixtures

Three committed files under `fixtures/`, all rendered from one hand-written
snapshot (`crates/infra/tests/database_golden.rs`): the market
`forever-eu-pvp-alliance` with nine records.

| File | Content | Consumer |
|---|---|---|
| `database_v4.lua` | The carrier. | The Lua spec decodes every record. |
| `database_v4.json` | Its JSON twin. | Humans, agents, the Rust JSON test. |
| `database_v4_decoded.lua` | The oracle: `return { meta = {…}, items = { [id] = record, … }, commodities = {…}, pets = {…} }` — every record as a decoder must read it, rates written as `bp / 10000`. | The Lua spec compares field for field. |

The nine records:

| Table and key | What it exercises |
|---|---|
| `items[25]` | A steady seller: four spans, listed, a rising trend, sold evidence, a 12-day sparkline, a vendor price. |
| `items[117]` | A listing that never sells: prices near 10 000 000 000 copper (five-byte varints), a present zero sale rate and zero sold, `supplyDays` 65535, a trend of 0, the top deal. |
| `items[2589]` | Seen today and gone: a `live` group with `seenFloor`/`seenQty` and no floor, dated today; a sold-source value. |
| `items[194784]` | One side of the dual-category id: a d7 span and never a credited sale, and a `live` group that holds nothing but `daysSinceListed` 3 — listed three days ago and not since, so no d1 block. |
| `commodities[191460]` | A losing craft, a listing without `qtySum` but with a `p05` (the two flags are independent), a one-day sparkline, a rising trend. |
| `commodities[191461]` | Bulk: quantities past a billion, a full 30-day sparkline, `lowRank30d` 10000, a falling trend. |
| `commodities[194784]` | The other side of the dual id, and the record with every group: the example of §5.10. |
| `pets[293]` | A pooled species: one span, no ledger field. |
| `pets[2546]` | A single-variant species with full groups; its listing carries no `p05`, a snapshot summary from before the column. |

The snapshot also carries the two sections, so both renderers pin them:
`names` for four records (one name with a double quote and a non-ASCII
character, escaped as header strings are), and two recipes — the losing craft
`commodities[191460]` with two reagents and `makes` 1, and one with `makes` 5.
The oracle lists both; the Lua spec compares them.

- A Rust test re-renders all three and asserts they are byte-identical to the
  committed files. `AMTRACKER_UPDATE_GOLDEN=1 cargo test -p amtracker-infra
  --test database_golden` rewrites them.
- Two more Rust tests keep the fixture honest: every carrier record must decode
  back to the snapshot, and an edit that drops a case (a flag never set, a sign
  never used) fails a coverage test.
- `.gitattributes` keeps the three files LF in every working tree; the byte
  comparison would otherwise fail on a CRLF checkout.
- Checked under Lua 5.1.5: the carrier loads through `A.BeginMarket`, its
  header arrives intact, and all nine words use the alphabet only.
- A Lua spec loads `database_v4.lua`, decodes each record and asserts
  field-for-field equality with `database_v4_decoded.lua`.
- Any change to the layout therefore fails one side unless both move together.

### 5.12 Names section

`m.names[itemID] = "Linen Cloth"` — the display name of every exported record
the tracker's catalog knows, in the catalog's locale, for the target's flavor.
It exists so the addon can turn a *name* into an *id* (§7.12): the recipe
tooltip carries reagent names and nothing else.

- Key: an item id exported in `items` or `commodities` (pets have no entry).
  Ascending; a key twice is a renderer refusal.
- Value: the catalog name, escaped into pure ASCII by the renderer's
  `lua_string_literal`: `"` and `\` escaped, every byte above 127 as a `\ddd`
  decimal escape. The addon compares names case-insensitively; two ids with
  one name are legal (it resolves to the lowest id).
- Source: one batched catalog read per export
  (`ItemCatalogRepository::names_for`), never a lookup per record. A record
  whose name the catalog does not hold has no line; the in-game fallback of
  §7.12.6 covers it.
- Size: about 25 bytes a name, so about 190 KB for a 7,600-record market.

### 5.13 Recipes section

`m.recipes[craftedItemID] = "14047:5,14050:3"` — the tracker's manual recipe
book (`[crafts].recipes`), one line per crafted item, for the addon's
crafted-item tooltip (§7.12): the exact reagents, where no tooltip text exists.

- Key: the crafted item's id. Ascending. Several recipes may craft one item,
  but a key twice would silently overwrite in Lua, so the renderer keeps the
  first recipe of an output — the row `crafts.crafts(target).ranked` ranks
  first, the very recipe whose quote the record carries (§6.3 step 6).
- Value: `reagent:qty` pairs joined by `,` in book order, then `*makes` when
  `makes` is not 1. A reagent the book crafts itself stays a plain reagent:
  the tooltip prices it at the latest p05 like any other.
- Size: 30–60 bytes a recipe; the book is hand-written, so a few KB at most.

## 6. Tracker implementation

### 6.1 Domain types

In `crates/core/src/domain.rs` (added in batch 1; batch 2 removed the v3
payload types):

```rust
pub struct DatabaseSnapshot {
    pub target: TargetId,
    pub market: MarketMeta,
    pub tracker_version: String,
    pub generated_at: i64,
    pub auctions_at: Option<i64>,
    pub commodities_at: Option<i64>,
    pub entries: Vec<DatabaseEntry>,          // sorted by item, then category
    pub names: Vec<NameEntry>,                 // sorted by item; §5.12 (batch 9)
    pub recipes: Vec<Recipe>,                  // sorted by item, one per output; §5.13 (batch 9)
}
// `DatabaseSnapshot::FEED_VERSION` is the contract version, 4.
pub struct MarketMeta {
    pub region: Option<String>,
    pub ruleset_id: Option<i64>,
    pub house_id: Option<i64>,
    pub connected_realm_id: Option<i64>,
    pub flavor: Flavor,
}
pub struct DatabaseEntry {
    pub item: ItemRef,                        // canonical grain (pets: level/quality/breed zeroed)
    pub category: Category,
    pub record: ItemRecord,
}
pub struct ItemRecord {
    pub spans: BTreeMap<Span, MetricBlock>,   // unchanged v3 block
    pub live: Option<LiveQuote>,
    pub value: Option<ValueQuote>,
    pub sold_count: Option<i64>,
    pub expired_count: Option<i64>,
    pub supply_days: Option<u16>,
    pub low30: Option<i64>,
    pub low_rank_30d_bp: Option<u16>,
    pub lows: Option<Vec<u8>>,
    pub vendor_price: Option<i64>,
    pub craft: Option<CraftQuote>,            // cost, profit, expected_profit
    pub deal: Option<DealMark>,               // rank, score_bp, discount_bp
}

// A group whose fields always travel together is one struct, so the encoder
// cannot be handed half of it. The JSON twin and the Lua record stay flat.
pub struct LiveQuote {
    pub listed: Option<LiveListing>,          // None: seen today, already gone
    pub seen: Option<SeenListing>,
    pub days_since_listed: Option<u16>,       // daysSinceListed on the wire
}
pub struct LiveListing {
    pub floor: i64,
    pub floor_qty: i64,
    pub listed: i64,
    pub qty_sum: Option<i64>,
    pub p05: Option<i64>,                      // the snapshot summary's own
}
pub struct SeenListing {
    pub floor: i64,                           // seenFloor on the wire
    pub qty: i64,                             // seenQty on the wire
}
pub struct ValueQuote {
    pub value7: i64,                          // always above zero
    pub samples7: i64,
    pub sold_median14: Option<i64>,
    pub trend_bp: Option<i64>,
}
pub struct CraftQuote {
    pub cost: i64,
    pub profit: i64,
    pub expected_profit: i64,
}
pub struct DealMark {
    pub rank: u32,
    pub score_bp: u32,
    pub discount_bp: u32,
}
pub struct NameEntry {
    pub item: ItemRef,
    pub name: String,                          // the catalog's display name
}
```

Batch 2 removed `FeedEntry` and `FeedSnapshot`. Kept under their names because
they are generic transport ports: `FeedFormat`, `FeedRenderer`, `FeedPublisher`,
`PublishedFeed`; `FeedRenderer::render` takes a `DatabaseSnapshot`. `CraftQuote`
and `DealMark` are `Copy`. `Recipe` in the snapshot is the book's own type
(item, makes, reagents), reused as it is.

### 6.2 Codec modules

- `crates/infra/src/pack.rs` — `ALPHABET`, `MAX_INTEGER`, `put_varint`,
  `put_zigzag`, `zigzag`/`unzigzag`, `to_text`, `from_text`, a `Reader`
  (`varint`, `zigzag`, `uint`, `byte`, `flag`, `finish`) and `PackError`. The raw
  varint reader is exact over the whole `u64` range; the `2^53 − 1` ceiling is
  applied to the integer a field carries. `basis_points` and `saturate_u16`
  are defined in `crates/core/src/domain.rs` — the export service converts
  ranks and rates with the same definitions the codec writes — and
  re-exported here.
- `crates/infra/src/record.rs` — `encode(&ItemRecord) -> String` and
  `decode(&str) -> Result<ItemRecord, PackError>`. The decoder is the Rust
  reference used by tests; the game runs the Lua one.
- `crates/infra/src/feed.rs` — `FeedCodec::carrier` and `FeedCodec::json_twin`
  render a `DatabaseSnapshot`; `FeedCodec` implements `FeedRenderer` over them
  (`Lua` is the carrier, `Json` the twin) and `FileFeedPublisher` is unchanged.
  The v3 renderers are deleted.
- Both renderers refuse a snapshot that would publish a wrong file rather than
  publish it: an identity filed under the wrong table, a pet below species
  grain, a record without a span, or keys that do not ascend (in Lua a
  duplicate key would silently overwrite another record).
- Header strings come from configuration, so they are escaped into pure ASCII
  (`lua_string_literal`): no value can end its line, or the file, early.
- The two sections render after the records (§5.2): their guard lines, then
  one line per entry in key order, names through the same escaper. The
  renderers refuse a non-ascending key and a key twice in either section, as
  they do for the record tables; the twin writes the two top-level keys of
  §5.10.

### 6.3 Export service

`crates/core/src/services/database_export.rs` replaces `feed_export.rs`:
`DatabaseExportService { history, snapshots, metrics, opportunities, crafts,
catalog, clock, tracker_version }` with
`build(&TargetConfig, &ExportOptions { spans, reagents }) -> Result<DatabaseSnapshot, _>`.
The target configuration supplies the market header (`MarketMeta`: region,
ruleset, house or connected realm, flavor); the composition root passes the
tracker version it writes into every header.

Algorithm:

1. `generated_at` — as v3. `auctions_at` / `commodities_at` — the `fetched_at`
   of each payload kind's newest snapshot.
2. Per category: identities from `history.items_with_data` over the longest
   span window; group by feed grain (pets by species); span blocks through the
   cached bulk paths — all exactly as v3. A group without any span block is
   omitted.
3. Facts from the prepared scan through a read accessor on
   `OpportunityService`: `facts(target, category)` answers a `ScanFacts` view
   and its `get(&identity)` an `ItemFacts` — `value7`, `sold_median14`,
   `samples7`, `median_now` and `median_prev` (for the trend), today's
   sighting, sold/expired counts, sold units, the 30 daily lows (oldest day
   first), the day of the last listing and the vendor price. An identity
   without a scan row has no facts and carries only what the snapshot knows.
   (The ledger recency is not exposed: the span blocks already carry
   `daysSinceLastSale` and `closuresSinceLastSale`.)
4. Live group from `snapshots.floors(target, kind, snapshot_id)` of the newest
   snapshot — **read directly, not from the scan**, so the min buyout never
   lags an ingest cycle. `seenFloor`/`seenQty` attach when today's fold floor
   undercuts the live floor (an equal floor is that listing, still up) and
   the newest snapshot lists anything at all — an empty snapshot proves
   nothing is gone, exactly as in the missed-deals list. `daysSinceListed` is
   0 for anything the snapshot lists; else `today −` the newest day the hour
   fold lists the identity on (`ItemFacts::last_listed_day`, today included),
   which rides the ranking's hourly low context (`LowContext::last_day`, off
   the same `daily_lows` read — no query of its own); else absent. A day past
   `today` reads as 0. `p05` is the snapshot summary's own: the store computes
   it as it records a snapshot — one sample per listing, by
   `metrics::nearest_rank`, the estimator behind the span blocks — and keeps it
   in `snapshot_item_floor.p05`. That column is a shape-guarded additive ALTER
   after the migration ladder (no schema version bump: a fresh file gets it
   from the schema batch, a file already at the current version after the
   ladder), with a partial index over the rows still carrying NULL so the
   read-side probe stays a seek; a snapshot whose floor rows predate the column
   is rebuilt from its retained listings on first read, once. The export adds
   nothing: `p05` travels as stored.
5. `low30` and `lowRank30d` computed with the ranking's own `low_rank`; the
   sparkline scales each low as `round(low × 128 ÷ reference)`, so the
   reference sits at mid-scale and anything above twice it reads as 255.
6. Crafts: `crafts.crafts(target).ranked`, first row per output, attached to
   the output's record in the category the craft was priced in.
7. Deals: `opportunities_in(&facts, category, 0.0, MAX, Score)` — the ranking
   over the very view the facts came from, so both describe one scan — the
   index in that order is the rank.
8. Attach groups per the rules of §5.6, sort, return.
9. Sections (batch 9, §5.12 and §5.13): `names` from one batched catalog read
   over the exported item ids — `ItemCatalogRepository::names_for(flavor,
   ids)`, a port method added for this, because `by_id` opens a transaction
   per call — in the catalog's locale; `recipes` from `crafts.recipes()`, the
   first recipe per output in the ranked order of step 6. `ExportOptions.reagents`
   (configuration `[export].reagents`, default `true`) empties both.

Cost: span blocks and scan facts are cached; the only new store reads are the
two floor queries per publish, and one catalog read when the sections are on.
Measured on a 7,570-record market: about 11 s
for the first export of a market (every span block computed), about 2 s
afterwards.

Tests: the attachment rules over hand-built facts (`database_export.rs`);
store-level integration tests of every group, pet pooling, dual categories,
crafts and the lossless render (`crates/infra/tests/database_export.rs`); the
scheduler's ordering and the routes (`crates/server/tests/web.rs`); the two
sections — batched names, the first recipe per output, the switch (§10).

### 6.4 Freshness and scheduler ordering

Before batch 2 `scheduler::run_pass` published the feed **before** refreshing
the prepared scans, and the manual `/api/fetch` path reuses `run_pass`. The
order since batch 2:

```
evaluate_alerts → run_prune_if_due → refresh scans (all categories)
                → publish feed (throttled)
```

Alerts stay first: they only need the cycle's own writes. A debounced scan
refresh may lag one scan TTL; that affects only slow-moving evidence, because
the live group comes from the snapshot directly.

### 6.5 Web routes

| Route | Change |
|---|---|
| `GET /feed.lua?target=` | Serves the v4 carrier. Unchanged path and content type. |
| `GET /api/feed.json?target=` | Serves the v4 JSON twin. |
| `GET /feed-slim.lua` | **Removed.** |
| `GET /api/addon/manifest` | The embedded addon bundle's manifest (§6.7). |
| `GET /api/addon/file/{path}` | One embedded addon file (§6.7). |

`ResponseCache::slim_feed` is removed, and with it the watchlist revision
counter that keyed the slim feed's cache (`WatchlistService::revision`).
`GET /api` links the addon manifest, the dashboard's feed section points at
it and at `addon-sync`, and the OpenAPI document, the `/api` directory and
the drift test cover every route: the file route is axum's wildcard
`{*path}` on the router and `{path}` in the document.

Both feed routes serve a file only when it is of the feed version this tracker
publishes. The carrier's header is read with the parser `addon-sync` checks a
download with, and has to name version 4 and the target asked for; the twin
has to declare version 4. Anything else on disk answers 404 with the reason,
as no publication does. A redeploy keeps the feed volume, so without this rule
the carrier an older tracker published would be served until its first
successful cycle republished it — and the current addon cannot load it.

### 6.6 CLI

- `export-feed` loses `--slim`; it writes `feed.lua` and `feed.json` under
  `<out>/<target>/`.
- New `addon-sync` (§6.7): it needs no config and no store, only a running
  tracker and the game's addons folder.

### 6.7 Addon bundle and sync command

The server binary embeds the addon's static files with `include_str!` in
`crates/server/src/addon_bundle.rs` — the TOC and every file it loads, the six
slot placeholders included — so the served addon always matches the served
feed format.

- `GET /api/addon/manifest` —
  `{ "addon": "AuctiMoggerDatabase", "version": "0.1.3", "feedVersion": 4,
  "files": [ { "path", "sha256", "size" } ] }`. `version` is the addon's
  own version, read from its TOC (`## Version:`) and pinned by a test to the
  addon's `A.VERSION`; `feedVersion` is `DatabaseSnapshot::FEED_VERSION`. The
  files are listed in the table's order, the TOC first.
- `GET /api/addon/file/{path}` — one embedded file, verbatim: `text/x-lua`
  for a `.lua` file, `text/plain` for the TOC, `Cache-Control: no-cache` (the
  URLs carry no version, so every cache asks again). Any other path is 404:
  the lookup reads the embedded table and never the filesystem.
- A test fails when the embedded table and `addon/AuctiMoggerDatabase/` on
  disk disagree in either direction — a file on one side only, or bytes that
  differ — and when a file the TOC loads is missing from the table. A new
  addon file is added to the table in the change that creates it.

```
auctimogger-tracker addon-sync --url <base> --addons-dir <Interface/AddOns>
                              [--market <target>=<slot>]... [--no-addon]
                              [--no-markets] [--dry-run] [--timeout-secs N]
```

The use case is `crates/core/src/services/addon_sync.rs`, run over two
ports: the tracker over HTTP (`HttpTrackerAddon`, `crates/infra/src/addon_sync.rs`,
`ureq`) and the addon folder on disk (`AddonFolder`: a temporary file beside
the target, then a rename). Placement and verification are therefore
unit-tested without a network or a disk.

1. Write the addon's static files into `<addons-dir>/AuctiMoggerDatabase/`
   when their bytes differ from what the folder holds. The sync's client hands
   a download to the service only after it matched its manifest entry's
   SHA-256, and the service holds it to the entry's size besides.
   A slot file is the exception: it holds a market between syncs, so its
   placeholder is written only where no file exists — which is what
   completes a fresh install. The addons directory itself is never created:
   a mistyped path must not grow an AddOns tree of its own.
2. Markets: `--market` placements first; then every target reported by
   `GET /api/health`, in order, into the free slots 1–6. A target that finds
   no free slot is a failure of the run (choose with `--market`), never a
   silent skip. Slots no run claims are left as they are.
3. For each market fetch `feed.lua?target=` and verify before replacing,
   as the addon verifies at load (§5.2, §5.9): the banner line present,
   `version = 4`, `target` as expected and a tracker target id, a non-empty
   `trackerVersion`, `generatedAt` no more than five minutes ahead of the
   clock, and the closing `A.EndMarket()` (a truncated download). A carrier
   that fails leaves its slot exactly as it was.
4. Print a table (slot, target, bytes, age) and remind to `/reload`. Exit
   status 1 on any failure; whatever can still run after a failure runs.
   `--dry-run` reports what it would write and writes nothing;
   `--timeout-secs` (60) bounds each request. The manifest must name this
   addon and feed version 4, or nothing is done.

Tests: slot assignment, carrier verification and every path of the service
over in-memory ports (core); the wire decoders, the hash check, the folder,
and a carrier rendered by the real codec passing the verifier (infra); the
routes, the drift and the manifest read back by the sync's own client, and a
sync against a live loopback server (server).

The release workflow attaches `AuctiMoggerDatabase.zip` (the addon folder
with placeholder slots, zipped by its Linux leg, which waits for the addon
gates) for manual installs. The Docker build context keeps only the deployable
addon folder.

### 6.8 Deletions

- v3 renderers and their tests; `ExportOptions.watchlist_only`.
- `scripts/verify_feed.lua`; the `generated_lua_passes_the_contract_verifier`
  test; the CI step that installs lua5.4 for it.
- `WatchlistService`'s revision counter (it existed for the slim feed cache).
- `crates/infra/tests/feed_export.rs`, replaced by `database_export.rs`.

### 6.9 Documentation to update

- `README.md`: "Feed contract (v3)" becomes "(v4)" and points here;
  "Feed the addon" becomes "AuctiMogger Database"; API table rows for the feed
  and the two addon routes.
- The README's Forever example pairs `forever-eu-pvp-alliance` with
  `house_id = 113`, which is the Horde house (Alliance is 111): fix it.
- `crates/server/src/web/openapi.rs`.
- The README's CLI table row for `addon-sync` and its API table rows for the
  two addon routes landed with batch 6, with the routes.
- `README.md` for the reagents sections (batch 9): the feed contract's carrier
  sample gains the two sections, the configuration table `[export].reagents`,
  and the crafting section the authoring snippet — a `/run` that prints a
  recipe's output, `makes` and reagent slots from the open profession window
  (`C_TradeSkillUI.GetRecipeSchematic`) to copy into `recipes.toml` by hand.

## 7. Addon implementation

### 7.1 Folder and TOC

```
addon/
  SPEC.md                       this file
  .luacheckrc  .luarc.json  .stylua.toml  .styluaignore
  spec/                         busted specs
    helpers/                    loader (the client's `...` for specs) and encode
                                (a spec-side encoder; never shipped)
  scripts/                      check_toc, check_compat, run_tests,
                                assert_lls_clean, ci_local, bootstrap-tools
  tools/                        gitignored: bootstrap-tools puts StyLua and
                                LuaLS here
  AuctiMoggerDatabase/          deployable folder (symlink into Interface/AddOns)
    AuctiMoggerDatabase.toc
    bootstrap.lua               composition root, loads last
    Core/                       pure Lua: pack, record, market, settings,
                                format, resolve, tooltip_lines, anchor,
                                panel_rows, feed_names
    Core/reagents/              the isolated reagents subsystem (§7.12, batch 10):
                                service, tooltip_source, book_source, rows
    Core/crates/                the isolated crates subsystem (§7.13, batch 14):
                                source, rows, service
    Adapters/                   compat, item_index, market_files, extra_tip,
                                tip_column, tooltip, options, public_api
    Market1.lua … Market6.lua   slots (tracked placeholders)
```

```toc
## Interface: 16001, 120100
## Title: AuctiMogger Database
## Notes: Auction house market database with detailed item tooltips.|n|cffff7d0a/amdb|r for options.
## Author: Riketta
## Version: 0.1.4
## Category: Auctions
## SavedVariables: AuctiMoggerDatabaseSettings
## SavedVariablesPerCharacter: AuctiMoggerDatabaseCharacter

# Core (pure Lua - no game API, CI-enforced)
Core/pack.lua
Core/record.lua
Core/market.lua
Core/settings.lua
Core/format.lua
Core/resolve.lua
Core/tooltip_lines.lua
Core/anchor.lua
Core/panel_rows.lua
Core/feed_names.lua

# Reagents subsystem (isolated - SPEC 7.12; remove this block to drop it - the name resolver above and Adapters/item_index.lua are shared with the crates)
Core/reagents/rows.lua
Core/reagents/book_source.lua
Core/reagents/tooltip_source.lua
Core/reagents/service.lua

# Crates subsystem (isolated - SPEC 7.13; remove this block to drop it)
Core/crates/source.lua
Core/crates/rows.lua
Core/crates/service.lua

# Market registration (must load before the slots)
Adapters/market_files.lua

# Market data slots (generated files land here - see addon/SPEC.md)
Market1.lua
Market2.lua
Market3.lua
Market4.lua
Market5.lua
Market6.lua

# Adapters
Adapters/compat.lua
Adapters/item_index.lua
Adapters/extra_tip.lua
Adapters/tip_column.lua
Adapters/tooltip.lua
Adapters/options.lua
Adapters/public_api.lua

# Composition root (must be last)
bootstrap.lua
```

A slot placeholder is one line:
`-- AuctiMogger Database market slot N (empty). Copy a tracker-generated feed.lua over this file, then /reload.`

The block above is the complete TOC. A line is added by the batch that creates
its file, because `scripts/check_toc.lua` requires every listed file to exist:
batch 3 shipped it without the five tooltip and options lines, which batch 4
added with their files, and without the reagents block and adapter line,
which batch 10 adds with theirs.

`addon/.styluaignore` exempts `AuctiMoggerDatabase/Market*.lua` from the
formatter: a carrier's record lines are longer than 120 columns by design, and
the tracker, not StyLua, owns their layout.

### 7.2 Module conventions

Carried over from the sniper's house style:

- Lua 5.1 only. Every module starts with `local _, A = ...` (or
  `local ADDON, A = ...` where it reads the addon name: an unread binding fails
  the unused-variable gates), registers into the namespace (`A.Core.Pack =
  Pack`) **and** returns its table. Nothing calls `require`: the client loads
  by TOC order. Specs load modules the way the client does, through
  `spec/helpers/loader.lua` (`loadfile(path)("AuctiMoggerDatabase",
  namespace)`), each from a fresh namespace, so a module that creates state at
  load time is re-created per spec.
- `Core/` references no game global; CI fails on any.
- EmmyLua classes with complete `@field` lists; `@param`/`@return` everywhere;
  no bare `table`/`any` where a shape is known.
- StyLua is canonical: spaces, indent 4, double quotes, column 120, LF.
- Every game API used is listed in `Adapters/compat.lua` and in the
  `.luacheckrc` / `.luarc.json` allowlists. luacheck (a real scope analysis,
  with an empty allowlist for `Core/`) and LuaLS enforce that code uses
  nothing else; `scripts/check_compat.lua` diffs the three lists against each
  other and scans the TOC-loaded files for unlisted events and `C_`
  namespaces. The global table is reached through `rawget` / `rawset`, never
  as `_G` by name.
- All persisted input is treated as untrusted: validated, dropped or clamped,
  never fatal at login.
- The clock is a seam: adapters read `A.clock()`, Core takes `now` as a
  parameter, and nothing else reads `time`.
- Comments and identifiers are plain ASCII. A user-facing string may carry the
  UTF-8 punctuation this spec shows (the em dash of §7.11).
- A Core module that needs another binds it under that module's own name
  (`local Settings = A.Core.Settings`): the compat guard reads a manifest name
  in `Core/` as the game global unless the file declares a local of that name
  first. The adapters' `Preferences` alias is for the files that could call
  the client's `Settings` API (§7.8).
- A dependency handed to an object that keeps its methods on the same table
  is never named like one of them: a dep named `status` once shadowed
  `Options:status()` and silenced `/amdb status`.
- A `---@class` block sits directly above the table it describes: the type
  checker binds it to the next definition, and a class separated from its
  table by constants or helpers has no fields.

### 7.3 Core modules

| Module | Responsibility |
|---|---|
| `Core/pack.lua` | `ALPHABET`, `MAX_INTEGER`; `fromText(text)` / `toText(bytes)`; `new(text)` gives a reader over one record: `varint(field)`, `zigzag(field)`, `uint(field, maximum)`, `byte(field)`, `flag(field, allowed)`, `finish()`. A reader raises on malformed input, with the Rust `PackError` text. |
| `Core/record.lua` | `Record.decode(text) -> record, nil` or `nil, message`; it never throws. Produces `AmdbRecord` (§7.3.1) with the derived methods of §5.8 and refuses exactly what the Rust decoder refuses. |
| `Core/market.lua` | `Market` (one loaded market) and `Store` (all markets): header validation, registration, lookups, primary binding, freshness tiers, change callbacks (§7.3.2). Pure: `now` is a parameter. |
| `Core/settings.lua` | `Settings.defaults()`, `coerce(saved)`, `coerceCharacter(saved)`, the per-line and switch setters, `setCoins(settings, on)`, `applyPreset(settings, name)`. |
| `Core/format.lua` | `Format.money`, `moneySigned`, `percent`, `percentBp`, `signedPercentBp`, `count`, `rate`, `age`, `days`, `supplyDays`; `COLORS` (the §7.5.4 table as escape strings), `PREFIX`, `colorize(name, text)`; the tiers `ageTier(seconds)` (muted, warn, hot, stale at 2 h, 12 h, 24 h), `rateTier(fraction)` (good at 0.5 and up, warn at 0.2 and up, else bad) and `trendTier(bp)`; `ageColor(seconds)` is the house color of an age's tier, with `stale` in `bad` — the one table the login line, the tooltip header and `/amdb status` read. `setCoinIcons(renderer)` installs a coin renderer (`fun(copper) -> string`, handed the whole non-negative amount) that `money` and `moneySigned` go through while it is set, or clears it with nil; the core never reaches for the client's `GetMoneyString` itself, and a renderer that raises or answers anything but a string is passed over for that call. |
| `Core/resolve.lua` | `Resolve.item(value)`, `Resolve.species(value)` and `Resolve.resolve(value) -> kind, id` from a number, a hyperlink or an `item:` / `battlepet:` string. |
| `Core/tooltip_lines.lua` | `TooltipLines.build(record, context) -> AmdbTipRow[]`, the pure row builder of §7.6: the primary frame's rows alone. A row is `left`, `right` (nil: a single line) and, for a sparkline, `bars`. The context carries the ages, the other markets' records, the collapse and Shift flags and the settings; the builder reads no clock. A contributor's rows (§7.12) are not among them: they fill a section frame of their own under the primary (§7.5.3). |
| `Core/anchor.lua` | `Anchor.side(ownerLeft, ownerRight, frameWidth, screenRight) -> "right" | "left"`, the pure side decision of §7.5.3; anything that is not four finite numbers answers the default side. `Anchor.point(side)` is the `SetPoint` arguments; `GAP` 8, `TOP_OFFSET` 10. `Anchor.fit(heights, roomBelow, roomAbove) -> direction, count` is the stack decision: below the primary, else above it, else as many as fit on the side with more room — the first the nearest, the farthest left out, a room below that cannot be read the default. `Anchor.stackPoint(side, direction)` is its `SetPoint` arguments; `STACK_GAP` 4. |
| `Core/panel_rows.lua` | `PanelRows.build(context) -> AmdbPanelRow[]`, the row model of the options panel (§7.8): the master switch, a button per preset, one checkbox per optional line, then Shift detail and the coin icons under a title, the primary-market picker under another, and the status line, each with its label and its hover help. `PanelRows.height(rows)` is the height the frame needs. Pure: the settings, the markets and the status line arrive in the context. |
| `Core/feed_names.lua` | `FeedNames.new()`, the `AmdbNameResolver` over the feed's `names` section (§5.12, §7.12.6): one index per market, built on first use, lower-cased name → lowest id. `FeedNames.chain(resolvers)` is one resolver that asks its members in order and answers the first id. Shared by every contributor that reads a tooltip's names (§7.12, §7.13); pure. |
| `Core/reagents/*` | The reagents subsystem of §7.12, loaded as one block: `service` (the ports, the set shape, `Reagents.new(deps)`), `book_source` (the pure source over §5.13), `tooltip_source` (the recipe-tooltip parser) and `rows`. Nothing outside §7.12 imports it. |
| `Core/crates/*` | The crates subsystem of §7.13, loaded as one block: `source` (the crate-tooltip parser), `rows` and `service` (the ports, the set shape, `Crates.new(deps)`). Nothing outside §7.13 imports it.

#### 7.3.1 `AmdbRecord`

```lua
---@class AmdbRecord
---@field spans table<string, table>     -- d1/d7/d14/d30 -> the v3 span block
---@field live AmdbLive|nil              -- floor, floorQty, listed, qtySum, p05, seenFloor, seenQty, daysSinceListed
---@field value7 integer|nil
---@field soldMedian14 integer|nil
---@field samples7 integer|nil
---@field trendBp integer|nil
---@field soldCount integer|nil
---@field expiredCount integer|nil
---@field supplyDays integer|nil         -- 65535 = unbounded
---@field low30 integer|nil
---@field lowRank30d integer|nil         -- bp
---@field lows integer[]|nil
---@field vendorPrice integer|nil
---@field craft AmdbCraft|nil            -- cost, profit, expectedProfit
---@field deal AmdbDeal|nil              -- rank, scoreBp, discountBp
```

An absent field is `nil`, never `false` or 0 (§5.7). The derived values of §5.8
are methods of this class: `reference()`, `valueSource()`, `saleRate14()`,
`saleRate180d()`, `daysSinceLastSale()`, `closuresSinceLastSale()`,
`soldPerDay()`, `atVendorFloor()` and `supplyUnbounded()`.

#### 7.3.2 `Store`

- `Store.new()`; `Store:begin(meta) -> builder, replaced` with `items`,
  `commodities`, `pets` (`replaced` is true when an unclosed builder was
  discarded); `Store:commit(now) -> market|nil, reports` validates and
  registers (§5.9). Every record is decoded once at commit: an undecodable
  entry is dropped, counted in `market.dropped`, and not kept. A rejected
  market is remembered: `Store:rejected()` returns `{ slot, target, reason }`
  entries.
- `Store:markets()` (slot order), `Store:get(target)`, `Store:primary()`,
  `Store:primaryTarget()`, `Store:explicitPrimary()`,
  `Store:primaryIsAmbiguous()`, `Store:setPrimary(target) -> ok, message` (the
  user action: it fails when the target is not loaded) and
  `Store:setExplicitPrimary(target|nil)` (the raw setter for a saved choice).
- Primary market resolution: the explicit per-character choice when that
  target is loaded; else the only loaded market; else the first market in slot
  order. With several markets and no choice the login status line says how to
  choose.
- A market replaced by a later slot keeps the later slot number and moves to
  the end of the slot order.
- `Store:record(itemID, category|nil, target|nil)` and
  `Store:petRecord(speciesID, target|nil)` decode on each call — about 30 µs,
  so there is no cache to invalidate. Callers get fresh tables and may keep
  them.
- `Store:onUpdate(callback) -> unsubscribe()`; `Store:fireUpdate()` runs the
  callbacks and returns the errors they raised (one failing callback is
  contained and the rest still run). Fired once after login, whenever the set
  of markets changes, and when `setPrimary` changes the effective primary.
- `Market:ageSeconds(now)` uses `generatedAt`;
  `Market:snapshotAge(kind, now)` uses `auctionsAt` / `commoditiesAt`;
  `Market:isStale(now)` is `age > 24 h`.
- `Store:stats(now)` — per market: slot, target, record counts (total and per
  table), age, stale, dropped records. The `Market` itself carries `slot`,
  `target`, the validated `meta`, `generatedAt` and `dropped`.

### 7.4 Adapters

**`Adapters/market_files.lua`** — creates the `Store` at load time (`A.store`)
and publishes `A.BeginMarket(meta)` / `A.EndMarket()`, the only functions a
carrier calls. `BeginMarket` replaces an unclosed builder (malformed file) and
reports it; `EndMarket` commits under `pcall`, so a store error is reported
and never fails the slot file. The module owns the seams every other adapter
reads: the clock (`A.clock()`, the only reader of `time`), the chat sink
(`A.chat`) and the report sink. Reports go through `A.Say(text, level)` with
level `info`, `warn` or `bad`: each is recorded in `A.reports` and printed at
once only when `A.verbose` is set; otherwise the bootstrap prints them once at
login through `A.TakeReports()`. `A.FormatReport(text, level)` is the one
place a report becomes a chat line. `A.SayNow(text, level)` is `A.Say` plus
that chat line at once: for something that goes wrong after login, when
nothing drains the record again and a quiet mode must not swallow it.

`A.ReportLegacyFeed()` serves the one carrier no loader ever sees: a version 3
feed, which is a plain table assigned to a global (`AuctiMoggerTrackerFeed`).
`bootstrap.lua` calls it once at its own load, after every slot has run; a
loaded version 3 feed is reported in bad, naming its version, and the global
is left alone (§5.9, §7.11).

**`Adapters/compat.lua`** — the manifest of every game surface the addon
touches, in tiers, plus `check(env|nil) -> { ok, missing, absentOptional }`
for `/amdb status` (it reads the global table through `rawget` and never
throws). The module publishes the tiers as `A.Compat.requiredGlobals`,
`requiredEvents`, `optionalGlobals`, `optionalEvents`, `authored`, the same
five arrays under `A.Compat.manifest` (what `scripts/check_compat.lua` reads)
and a `fallbacks` table with one sentence per optional entry:

| Tier | Surface |
|---|---|
| Required globals | `CreateFrame`, `GameTooltip`, `UIParent`, `time`, `SlashCmdList` |
| Required events | `ADDON_LOADED`, `PLAYER_LOGIN` |
| Optional globals | `TooltipDataProcessor`, `Enum`, `ItemRefTooltip`, `issecretvalue`, `IsShiftKeyDown`, `IsControlKeyDown`, `Settings`, `MenuUtil`, `GetMoneyString`, `print` |
| Optional events | `MODIFIER_STATE_CHANGED`, `PLAYER_LOGOUT` |
| Authored | `SLASH_AMDB1`, `SLASH_AMDB2`, the namespace table `AuctiMoggerDatabase`, the primary frame `AuctiMoggerDatabaseTip` and the section frames `AuctiMoggerDatabaseSection1` and `AuctiMoggerDatabaseSection2` (named frames: the client creates their globals, and those of their font strings) |

No `C_AuctionHouse` function appears anywhere, not even in a string.

**`Adapters/extra_tip.lua`** — one attached frame, `A.ExtraTip.new(name, clamped)`.

- One `GameTooltip` created with `CreateFrame("GameTooltip", name, UIParent,
  "GameTooltipTemplate")`, stratum `TOOLTIP`: the column's primary under
  `AuctiMoggerDatabaseTip`, clamped to the screen; a section under
  `AuctiMoggerDatabaseSection<n>`, not clamped, since the column's fit decides
  where it goes (§7.5.3), and untitled — its first line in the text font, where
  the template's header font made a section's one line read larger than the
  panel's in game (§11, the follow-up on the section's header font). It has no
  owner until it is shown.
- `ExtraTip.new(name, clamped, titled)`, `:show(owner, rows)`, `:place(owner, width)
  -> side`, `:stack(previous, point, relativePoint, offsetY)`, `:hide()`,
  `:isShown()`, and the reads `:width()`, `:height()`, `:top()`, `:bottom()`
  and `ExtraTip.measure(object, method)`, all in pixels. Every show starts by
  hiding, sets its owner and then clears the lines: nothing of the previous
  tooltip lingers.
- The owner is the tooltip the frame attaches to, and it is set on every
  show (`SetOwner(owner, "ANCHOR_NONE")`, before the lines and the `Show`).
  That is how the default UI shows a `GameTooltip`: its comparison tooltips,
  which stand beside the item tooltip as this frame does, set it on every
  comparison. LibExtraTip and TSM set theirs on every attach. Set once, at
  creation, it left the frame down in game (§11, second follow-up).
- Rows render through the native `AddLine` / `AddDoubleLine`. A sparkline row
  is a caption line plus one `Texture` a day (at most 30, 3 px wide, 4 px
  apart, 1 to 10 px tall by the day's byte), created on demand and anchored
  to the row's own font string (`<frame>TextLeft<n>`), so the bars follow the
  row wherever the client lays it out. A client that cannot draw them skips
  them; nothing raises for decoration.
- Every layout read is pcall'd and `issecretvalue`-screened. A number that
  cannot be read is missing, and a missing number leaves the frame on its
  default side.
- Positioning (§7.5.3) happens inside `show` and again through `place`,
  which the column calls when the owner is shown or resized: the hook ran
  before the owner's own `Show`, so the first placement reads the edges the
  owner had before it was laid out. A column hands `place` the width to decide
  by, its widest frame's, and reads the side back.

**`Adapters/tip_column.lua`** — the column, `A.TipColumn.new()`: the frames
of one tooltip shown, placed and hidden as one (§7.5.3). The primary, with
the market rows, is created with the column; a section's frame — one per part
a contributor built (§7.12) — the first time it is needed, and kept.
`MAX_SECTIONS` is 2, the two named frames the manifest lists. `show(owner,
parts)` renders every part into its frame; `place(owner)` decides the side
once, from the widest frame, and stacks the sections by `Anchor.fit` over the
heights they now have, each on the frame before it by a live anchor: a
section beyond the fit comes down, and one that fits again on a later `place`
is rendered anew from its part. `hide()` takes every frame down.

**`Adapters/item_index.lua`** — the client's item cache as a name resolver,
`A.ItemIndex.newIndex({ store })`, and the client's own `Use:` label,
`A.ItemIndex.useLabel()`: the shared game side of every contributor that reads
a tooltip's names (§7.12.6, §7.13.3).

**`Adapters/tooltip.lua`** — hooks, lifecycle, Shift and Ctrl, re-entrancy guard
(§7.5). `Tooltip.new({ store, settings, say })` creates the column and hooks
nothing; `register()` installs the hooks once and answers the path in use
(`processor`, `script` or `none`, kept in `path` for `/amdb status`).
`onTooltip(owner, data)` is the hook entry: it asks the contributor first,
whatever the market holds, then builds the primary's rows and a part for a
section frame (`sections`, never for a collapsed owner; more parts than the
column holds are left out from the last, reported once) for each contributor
that answered — or, without a record, the first section alone under the
header (`alone`) — and displays the parts as one pending. `onModifier(key)` is
the Shift rebuild and the entry of a Ctrl key, which `onControl` answers by
hiding the column or restoring it; `setEnabled` / `isEnabled` the master
switch, `hide` / `isShown` the column's state.

**`Adapters/options.lua`** — the `/amdb` slash command (§7.7) and the options
panel (§7.8). `Options.new({ store, settings, character, tooltip, say,
persist, statusLine })`, `register()`, `run(msg)`, and for the panel
`registerPanel()` and `refreshPanel()`. Every change of either goes through
one `apply` method (`applyEnabled`, `applyLine`, `applyPreset`, `applyShift`,
`applyCoins`, `applyMarket`) that changes the setting, writes it back and
refreshes the panel; the command then answers in chat, and the panel says
nothing. `applyCoins(on) -> ok, message` refuses `on` on a client without
`GetMoneyString` and leaves the setting as it was (the panel's box comes back
to it); `syncCoins()` brings the formatter in line with the setting — the
client's money string (`GetMoneyString(copper, false, false, true)`: no
thousands separators, copper whenever there is any, zero as the gold coin)
through `Format.setCoinIcons` while it is on, the text form otherwise.

**`Adapters/public_api.lua`** — publishes the namespace table as the global `AuctiMoggerDatabase`, and `GetAuctionBuyout` as a global function of its own (§7.9).

**`bootstrap.lua`** — the composition root; owns one frame and the
SavedVariables lifecycle.

- At load, last of the TOC, after every slot has run: `A.ReportLegacyFeed()`
  says a version 3 feed left in a slot (§7.11).
- `ADDON_LOADED` (its own addon) → `loadSettings`: the two saved tables are
  coerced (§7.7) into the live `A.settings` and `A.character`, written back
  in their clean shape, and this character's chosen primary market is
  applied. `A.PersistSettings()` writes both back; it runs after every change
  and again at `PLAYER_LOGOUT`.
- `PLAYER_LOGIN` → the tooltip adapter, the options and the options panel
  are built once, each under `pcall`: what cannot start is reported in bad
  and left out, and the login goes on. A client without the `Settings` API
  gets the one-time note of §7.8 instead. Once the options exist,
  `options:syncCoins()` applies the saved `coins` setting before any tooltip
  is built. Then the status line of §7.11 (a
  pure function of the store and `now`, handed to the panel as well), the
  recorded reports, and `fireUpdate()` with each callback error reported
  once in bad. A login that no `ADDON_LOADED` preceded (a client whose event
  was refused) loads the settings itself.
- `MODIFIER_STATE_CHANGED` → the tooltip adapter's `onModifier`.
- The optional events are registered under `pcall`: a client that refuses one
  loses the feature it carries and keeps the login.

### 7.5 Tooltip design

#### 7.5.1 Hook registration

- Preferred: `TooltipDataProcessor.AddTooltipPostCall(Enum.TooltipDataType.Item, fn)`
  for the `GameTooltip` and `ItemRefTooltip` globals only. Comparison
  tooltips are skipped, like the sniper's tooltip did.
- Fallback when the processor is absent: `HookScript("OnTooltipSetItem")` on
  the same two frames. Never both.
- Battle pets: where `Enum.TooltipDataType.BattlePet` exists, the same
  post-call resolves the species from `data.id`. Nil-guarded, optional.
- Identity: the processor payload's `id`, else a pcall'd `GetItem()` link parse
  with every read `issecretvalue`-screened.
- Only the `GameTooltip` and `ItemRefTooltip` globals are attached to, both
  read at call time. The record is looked up in the primary market, items
  before commodities (§5.3); the other markets are read in that same pool.
- The pet post-call is a second registration of the same entry point. Where
  `BattlePet` is missing, only that registration is left out; a processor
  that raises on the item type falls through to the script path.

#### 7.5.2 Lifecycle

1. Post-call → resolve identity. The master switch off, or an identity that
   cannot be read: the column is hidden. The contributors (§7.12, §7.13), in
   order of priority, are asked first, whatever the market holds, and what each
   answers is kept, because the Shift rebuild of step 6 runs without a payload.
   Then `Store:record()`: with a record, the primary's rows; without one, a
   contributor's section stands alone — the header, then its rows, in the
   primary frame (a bind-on-pickup recipe, an item the auction house never
   listed); without one and without a section, the column is hidden.
2. Build rows with `Core/tooltip_lines.lua` for the primary, and each
   contributor's rows (§7.12, §7.13) for a section frame of its own — never
   for a collapsed owner, at most two, a third left out from the last and
   reported once — and show the column at once,
   inside the hook. The owner's own shown state is not consulted: the client
   calls the post-calls before its own `Show` of the owner
   (`TooltipDataHandlerMixin:InternalProcessInfo`) and shows it as soon as
   the hook returns. This is the order the default UI's comparison tooltips,
   LibExtraTip and TSM are shown in.
3. Item data processed on any other tooltip (a comparison tooltip, an
   embedded one) is ignored: nothing is rendered and nothing is taken down.
4. Hide on the owner's `OnTooltipCleared` and `OnHide` (instance hooks
   installed once at login) and before every re-show. The client re-processes
   a shown tooltip every 0.2 s (`GameTooltip_OnUpdate`): each pass clears it
   and calls the post-call again, so the column goes down and up inside one
   call, and no frame is rendered without it.
5. Place again on the owner's `OnShow` and `OnSizeChanged`: the hook ran
   before the owner was laid out (§7.5.3).
6. `MODIFIER_STATE_CHANGED` for Shift rebuilds a shown frame at the new detail
   level, at once. The contributor's kept answer is rendered again at that
   level; its lines are not re-read. The owner's `Show` is never called, though LibExtraTip and
   TSM call it for the final layout: the client's own code
   (`GameTooltipDataMixin:SetWorldCursor`) warns that a tooltip shown by addon
   code taints what it reads back from it.
7. `MODIFIER_STATE_CHANGED` for Ctrl takes a shown column down and keeps what
   it rendered; the release builds it again, at the detail level the keys say
   then, from the kept set. While Ctrl is held, every build — the hook, the
   client's 0.2 s re-process, a Shift rebuild — keeps the column down instead
   of showing it: a hover under Ctrl shows nothing, and on the processor path
   the re-process alone restores the column on release, without the event. The
   key's own state is read (`IsControlKeyDown`), not the event's direction:
   with both Ctrl keys down, the first release changes nothing. The owner's
   clear and hide and the master switch forget the kept display. The owner is
   not touched, and there is no setting: the column is only ever deferred,
   never changed.
8. Rendering is pcall-wrapped behind a busy guard; the first error is reported
   once, and a render that raised takes the column down.

Taint: the frames are ours and unprotected; every write is cosmetic. The owner
is only read. Nothing is combat-gated.

#### 7.5.3 Anchoring

`Core/anchor.lua` decides the side from four numbers in one coordinate space:
the owner's left and right edges, the column's width — its widest frame's —
and the screen's right edge. The adapter converts with `GetEffectiveScale()`.

- Default: the primary's top-left at the owner's top-right, 8 px gap.
- If that would cross the screen's right edge: mirror to the owner's left.
- Vertically the primary's top aligns with the owner's top minus 10 px.

`Anchor.point` turns the side into those `SetPoint` arguments:
`TOPLEFT` / `TOPRIGHT` / `+8` / `-10` on the right, `TOPRIGHT` / `TOPLEFT` /
`-8` / `-10` on the left. The screen's right edge is `UIParent`'s. A number
that cannot be read leaves the frame on the default side; the primary is
clamped to the screen either way.

The side is decided when the column is shown and again each time its owner is
shown or resized: the hook runs before the owner's own `Show`, so the first
decision reads the edges of the tooltip that was there before.

**The stack.** The section frames follow the primary, one per part a
contributor built, in registration order, which is the order of priority:

- Below the primary: each section's top edge at the frame before's bottom
  edge, 4 px apart (`STACK_GAP`), on the same side edge, by a live anchor — an
  owner that grows after the hook re-stacks the column without a second pass.
- `Anchor.fit(heights, roomBelow, roomAbove)` decides where: below when
  everything fits between the primary's bottom and the screen's bottom; above
  the primary, the first still the nearest, when everything fits between the
  screen's top and the primary's top and not below; otherwise on the side with
  more room, as many as fit from the first. Whatever is left out is the
  farthest from the primary. Each section takes its height and a gap. A room
  below that cannot be read answers the default, below and all of them — a
  value that could not be read must not hide a frame — and a room above that
  cannot be read is no room.
- A section is not clamped to the screen: the fit decides where it goes, and
  the client shifting it onto the screen would slide it over the primary. A
  section beyond the fit comes down; one that fits again when the column is
  placed again is rendered anew from its part. A section is untitled: the
  template gives a tooltip's first line its header font, which suits the
  primary's title and made a section's one data line read larger than the
  panel's, so a section takes the text font there — the client's own
  `SharedNoHeaderTooltipTemplate`, its two KeyValues, applied from Lua.
- `Anchor.stackPoint(side, direction)` turns the side and the direction into
  the `SetPoint` arguments: `TOPLEFT` / `BOTTOMLEFT` / `-4` below on the
  right, `BOTTOMLEFT` / `TOPLEFT` / `+4` above; the right edges on the left.

A section's height is read right after its `Show()`, as the primary's width
always was for the side. The anchors are live, so a wrong first read only
miscounts what fits; the owner's `OnShow` follows the hook at once and the
fit is taken again there, with the frames as laid out.

#### 7.5.4 Colors

| Name | RGB | Used for |
|---|---|---|
| brand | `#ff7d0a` | Header title |
| muted | `0.60, 0.63, 0.70` | Labels, secondary text |
| dim | `0.40, 0.43, 0.50` | Hints, footer |
| good | `0.24, 0.78, 0.45` | High sale rate, gains, deal badge |
| warn | `1.00, 0.82, 0.00` | Medium sale rate, 2–12 h age |
| hot | `1.00, 0.50, 0.25` | 12–24 h age |
| bad | `1.00, 0.25, 0.25` | Low sale rate, losses, stale |

Age badge of the record's own snapshot (auctions or commodities): under 2 h
muted, 2–12 h warn, 12–24 h hot, over 24 h `stale` in bad. In the tooltip
header the badge is that snapshot's age — the commodities stamp for a
commodity, the auctions stamp for everything else, pets included — and the
market's own `generatedAt` age when the header lacks the stamp. Labels are
muted, hints and the footer dim.

### 7.6 Tooltip lines

Standard level, every optional line on:

```
 AuctiMogger Database                    forever-eu-pvp-alliance · 58m
 Min buyout                 380g 50s  ×214
 Live p05                   382g
 Market value               402g 10s  sold  -3%
 Sale rate (14d)            36%  (34 of 94 sold)
 Sold                       31.6/day · supply 39d
 Last sale                  2d ago
 Last listed                today
 30-day low                 350g  · 80% of days higher
 30 days                    [ sparkline: 30 bars, lowest daily ask ]
 Crafting                   2100g -> +1900g  (exp. +684g)
 Deal                       #12 · 38% under value · score 0.71
 forever-eu-pvp-horde       442g 31s  +10%
 forever-eu-pvp-blackwater  382g  -5%
```

Both samples of this section are the record of §5.10 — completed where its
JSON writes `...` with a fortnight of 443 units sold and two more markets —
25 minutes after its auctions stamp and 58 after its commodities stamp. A
spec pins each line for line.

| Line | Shown when | Text |
|---|---|---|
| Header | always | Title in brand; right: `target · age`, the age in its tier color (§7.5.4). |
| **Min buyout** | always | `money(floor)` + dim `  ×floorQty`; good `  ≤ vendor` when `atVendorFloor()`. Not listed but seen today: dim `none listed · seen today money(seenFloor) ×seenQty`. Otherwise dim `not listed`. |
| Live p05 | `p05` on, `live.p05` present | `money(p05)`. It stands right under `Min buyout`, beside the floor it is drawn from: the sniping level of the newest snapshot (§5.6). Left out for a listing from a summary that predates it, and not repeated in the Shift detail, which shows each span's own p05. |
| **Market value** | always | `money(reference)` + dim source word (`sold` / `listed` / span name) + signed `trendBp` percent in good or bad (muted at zero) when present; dim `unknown` without a value. |
| **Sale rate (14d)** | always | Percent in the rate color + dim `  (soldCount of soldCount + expiredCount sold)` when both counts exist. Without a 14-day rate the label reads `Sale rate (180d)` and the counts are left out: they describe the fortnight. Dim `no evidence` without any rate. |
| Sold | `sold` on, `soldPerDay()` known | `x.x/day`, then ` · supply Nd` when `supplyDays` is known, or ` · supply ∞` when it is saturated or unbounded. |
| Last sale | `lastSale` on, `daysSinceLastSale()` known | `today`, `1d ago`, `Nd ago`. |
| Last listed | `listed` on, `live.daysSinceListed` present | `today`, `1d ago`, `Nd ago`: when the item was last seen listed, which is another question than when it last sold (§5.6). It shows beside `not listed` too: that is where it says most. |
| 30-day low | `low` on, `low30` known | `money(low30)` + dim `  · N% of days higher` from `lowRank30d`. |
| Sparkline | `sparkline` on, `lows` present | Caption `30 days`; bars from `lows`. |
| Crafting | `craft` on, `craft` present | `money(cost) -> ±money(profit)` + dim `(exp. ±money(expectedProfit))`; losses in bad. |
| Deal | `deal` on, `deal` present | good `#rank · N% under value · score x.xx`. |
| Other markets | `markets` on | One line per other loaded market that has the item in the same pool: its target id as a muted label; `money(reference)` and, against the primary's reference, a signed percent. |

A contributor's rows (§7.12.7) are not lines of this frame: a `Reagents` block
is a section frame of its own under the primary (§7.5.3), one line at the
standard level, the block under Shift. Alone — an item the market has no
record of — the block comes under the header in this frame, with no market
rows.

Shift-held detail replaces the optional lines with:

```
 Sold median (14d)          402g 10s
 Value basis                7-day listing value  · 214 listings
 Listed                     618 listings  · 1,234 units
 Vendor sell                12g 50s
 Supply                     39 days  (1,234 listed ÷ 31.6/day)
 Sale rate (180d)           31%
 Closures since last sale   61
 Snapshots                  auctions 25m · commodities 58m ago
 d1   median 401g           p05 380g · p95 420g · 58 seen · 9 sold
 d7   median 431g           p05 380g · p95 512g · 214 seen · 210 sold
 d14  median 431g           p05 385g · p95 512g · 300 seen · 443 sold
 194784 · commodity · feed v4
```

Each line is omitted when its data is absent. `Supply` explains the tracker's
division (§5.6, listed quantity ÷ the daily pace) with the two numbers it
divided, and reads `at least 65535 days` for the saturated figure. `Sale rate
(180d)` is left out when the basic line already shows that rate. `Snapshots`
names each stamp the header carries: `auctions 25m ago` when it is the only
one. The span rows follow wire order, with `· N sold` only where `qtySold` is
known. The footer names the item id ungrouped (a player pastes it into a
lookup), the category and the carrier's version. A collapsed owner tooltip
(`IsTooltipCollapsed()`) always renders the three basics only, whatever is
held or switched on. Ctrl held hides the frame altogether, at either level
(§7.5.2 step 7).

The contributor's rows (§7.12) follow the span rows and precede the footer:
the `Reagents (p05)` total, one `  name  ×qty   p05` line per reagent (dim `—`
unpriced; `×qty` left out for one), and `Crafts  name  money(reference)` for
a recipe item whose output resolved. A collapsed owner renders none of them.

### 7.7 Settings and slash command

Saved in `AuctiMoggerDatabaseSettings` (account):

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `true` | Master switch. |
| `lines` | absent | Optional line overrides; absent key = on. Keys: `p05`, `sold`, `lastSale`, `listed`, `low`, `sparkline`, `craft`, `reagents`, `crates`, `deal`, `markets`. |
| `shiftDetail` | `true` | Shift shows the detail level. |
| `coins` | `false` | Prices as the client's own coin icons (`GetMoneyString`) instead of text, in tooltips and in chat. Needs the API (§7.4); on a client without it the setting stays off and `/amdb coins on` says why. |
| `reagentsTooltip` | `true` | The recipe-tooltip parser source of §7.12. Off, the recipe-book source answers alone; the `reagents` line itself stays where it is. |

`AuctiMoggerDatabaseCharacter` (per character): `primaryMarket` (string, the
chosen target id).

Coercion is strict: only literal `true` / `false` count; anything else is the
default. The three basics have no switch.

The bootstrap loads the two tables into `A.settings` and `A.character` and
writes both back after every change and again at the logout: nothing a player
chose waits for the logout to be saved.

Every change the command makes goes through an `apply` method that the
options panel shares (§7.8), so the two cannot disagree.

`/amdb` (alias `/auctimoggerdb`):

| Command | Effect |
|---|---|
| `on` / `off` | Master switch. |
| `status` | Markets (slot, target, records, age, stale, dropped), primary market, switch, preset. |
| `market` / `market <target>` | List markets / choose this character's primary market. |
| `lines` | List optional lines with their state. |
| `basic` / `standard` | Presets: optional lines all off / all on. |
| `<line> on` / `<line> off` | Toggle one optional line. |
| `shift on` / `shift off` | Shift detail. |
| `coins on` / `coins off` | Prices as coin icons instead of text (§7.4, `applyCoins`). |
| `reagents` | The reagents subsystem's state (§7.12): the line, the parser switch, the primary market's `names` and `recipes` counts, the game index's size. |
| `reagents on` / `reagents off` | The `reagents` line — the line key's own form. |
| `reagents tooltip on` / `reagents tooltip off` | The recipe-tooltip parser alone (§7.12). |
| `decode <item>` | Debug: print every decoded field for the item. |
| `help` | The list above. |

`/amdb` alone and `help` print the list; an unknown command says so, in warn,
and prints it. Answers reach chat at once: data rows plain, a reply behind the
addon title. A command that raises says so instead of showing a Lua error.

`/amdb status` opens like the login line (`AuctiMogger Database: on · preset
standard · shift detail on · tooltip hooks: processor`; ` · coin icons on`
follows while they are on), prints one row per
market (slot, target, records by table, age, `primary`, `stale`, dropped
records), then every market a slot file could not register, the choice to make
when the primary is ambiguous or names an unloaded market, each client surface
the manifest lists and the addon lacks (a missing required one in bad, each
absent optional one with its fallback sentence), and the reports recorded
since the login line. The preset reads `basic`, `standard` or `custom`.
`decode <item>` takes an id, a link or an `item:` / `battlepet:` string and
prints the raw numbers, an absent field as `-`.

### 7.8 Options panel

Interface → AddOns → AuctiMogger Database. A canvas category of our own,
registered at the login with `Settings.RegisterCanvasLayoutCategory(frame,
"AuctiMogger Database")` and `Settings.RegisterAddOnCategory(category)`: the
two calls are all this addon needs from that API, and they exist unchanged
since the API appeared. Where the global is missing, or cannot register a
canvas, the panel is skipped with one muted note at the login — `no options
panel on this client — the /amdb command covers everything` — and the slash
command covers everything. A panel that raises while it is built (a template
this client lacks) is reported in bad and left out: nothing half-built reaches
the client, and the command stays. The two registration calls are guarded the
same way: a client whose Settings API raises there gets the same report, and
no panel state is left behind for a later call to mistake for a registered
panel.

**The frame.** `CreateFrame("Frame", nil, UIParent)`, 600 wide and as tall as
its rows, hidden until the Settings UI parents it to its canvas. Only its
top-left corner is anchored (`AddAnchorPoint("TOPLEFT", 16, -16)`), so the
height is the frame's own. It is built once, and registered only once every
control exists.

**The rows** come from `Core/panel_rows.lua` (§7.3), in this order, and the
adapter builds one region per row:

| Row | Control |
|---|---|
| Enable tooltips | A checkbox: the master switch, read as the tooltip adapter reads it (on unless literally off). |
| Preset | A button per preset of the settings module: `Basic`, `Standard`. |
| Tooltip lines | A title, in the brand color. |
| One checkbox per optional line | In the settings module's order and state; the label and the hover help of each are in the row model. |
| Hold Shift for detail | A checkbox: off unless literally on. |
| Coin icons for prices | A checkbox: off unless literally on. A click that asks for them on a client without `GetMoneyString` changes nothing, and the box comes back off. |
| Parse recipe tooltips | A checkbox for `reagentsTooltip` (§7.12): on unless literally off. |
| Market | A title, in the brand color. |
| Primary market | A picker button naming the primary market; see below. |
| The status line | The login line of §7.11, as the clock has it, wrapped within 560 pixels; unwrapped on a client that cannot wrap. |

Every control is a frame this file creates, on a template the sniper runs on
Forever as well: `UICheckButtonTemplate` for a checkbox (its label a font
string to the right of the box, inside the box's hit rectangle, so the label
takes the click too) and `UIPanelButtonTemplate` for a button. A checkbox's
template toggles nothing by itself: the new state is read before the box is
set. Each control that has help shows it on hover in the client's
`GameTooltip`, at the cursor (`ANCHOR_CURSOR`): the label in the brand color,
one line of body text. Help is decoration: a client without a usable tooltip
gets none and raises nothing.

**The primary-market picker.** Where the client has `MenuUtil`, a click opens
its own menu with one radio entry per loaded market, read from the store at
every opening; the chosen one goes through `applyMarket`, the command's own
path. Without a usable menu (the global absent, or it raises on opening) a
click moves to the next market in slot order, round to the first: the
sniper's pattern. With no market loaded the picker reads `none loaded` and is
disabled.

**The refresh.** A shown frame refreshes itself on its own `OnUpdate`, at
most once a second, and every `apply` refreshes it at once, so a change made
through `/amdb` while the panel is open shows without a reload and the status
line's age stays current. A refresh updates the controls in place; a row of
another kind at an index takes the old controls down (a frame cannot be
destroyed) and builds its own. The first error takes the panel out of service
and is reported once in bad, so a broken panel never breaks a command.

**Nothing runs on the open or close path.** The frame has no `OnShow`,
`OnHide`, `OnRefresh`, `OnCommit` or `OnDefault`, although the Settings API
documents `OnRefresh` for a canvas: Mastercraft ships its canvas the same way
on Forever, where addon code on that path got Log Out and Exit blocked. A
hidden frame is left alone, since a hidden frame's `OnUpdate` does not run.

Taint: the frame and its controls are ours and unprotected; the Settings UI
only shows, hides and reparents the frame.

The adapter binds `Core/settings.lua` under another name (`Preferences`): a
local named `Settings` would shadow the client's global in the one file that
calls it.

### 7.9 Public API

The addon's namespace table, published as the global `AuctiMoggerDatabase`:

> The shorter `AuctiMoggerDB` is deliberately not used: the sniper declares it
> as a SavedVariables name, and the client overwrites that global when the
> sniper loads.

| Function | Result |
|---|---|
| `VERSION`, `FEED_VERSION` | `"0.1.3"`, `4` |
| `GetMarketInfo(item, opts)` | An `AmdbMarketInfo` table, or `nil`. `opts.category` and `opts.market` are optional. |
| `GetSpans(item, category)` | The v3-shaped span table `{ d1 = {…}, … }`, or `nil` when unknown or stale. |
| `GetMarkets()` | Array of `{ target, slot, records, generatedAt, ageSeconds, stale }`. |
| `GetPrimaryMarket()` | The primary target id, or `nil`. |
| `OnUpdate(callback)` | Runs `callback()` once at login and on market changes; returns an unsubscribe function. |
| `GetAuctionBuyout(item)` | The reference value in copper (Tekkub's convention). Chains to a previously defined `GetAuctionBuyout` when unknown. |

`item` is an item id, an item link or an `item:` string; pets take a
`battlepet:` link or a species id through `GetMarketInfo`'s `opts.species`; for
a pet `itemID` is the species id and `category` is `pet`.
`snapshotAgeSeconds` is the age of the record's own snapshot (auctions;
commodities for a commodity), nil when the header lacks that stamp.

`AmdbMarketInfo` is flat, camelCase and fresh per call: `itemID`, `category`,
`market`, `generatedAt`, `ageSeconds`, `snapshotAgeSeconds`, `stale`,
`floorNow`, `floorQty`, `listedNow`, `p05Now`, `seenFloor`, `daysSinceListed`, `value`, `valueSource`,
`trend`, `soldMedian14`, `saleRate`, `saleRate180d`, `soldCount`,
`expiredCount`, `soldPerDay`, `supplyDays`, `daysSinceLastSale`,
`closuresSinceLastSale`, `low30`, `lowRank30d`, `vendorPrice`, `craft`, `deal`,
`spans`. Fractions are plain numbers; absent fields are `nil`. `craft`, `deal`
and `spans` are fresh copies. Only `GetSpans` goes silent on a stale market:
`GetMarketInfo` still answers, with `stale` set.

### 7.10 SavedVariables

Only settings are persisted. No market data ever reaches SavedVariables.

### 7.11 Login status line

- `AuctiMogger Database: 2 markets · primary forever-eu-pvp-alliance · data 25m old`
- No data: `AuctiMogger Database: no market data — copy the tracker's feed.lua over Market1.lua` (bad).
- Several markets, no choice: append `· several markets loaded, pick one: /amdb market <id>`.
- Stale market: `· forever-eu-pvp-horde is 2d old — resync` (hot).

The count reads `1 market` or `N markets`. The age is the primary's, colored by
its age tier (§7.5.4). The resync suffix is appended once per stale market
other than the primary, whose age the line already shows. The reports recorded
while the slot files loaded follow on their own lines, each in the color of its
level, and the update callbacks run after them.

A version 3 feed left in a market slot is among those reports, in bad: `a
version 3 tracker feed is in a market slot and was not read — update the
tracker and download the market again (that slot file opens with
AuctiMoggerTrackerFeed)`. Said once, at load; no slot can be named.

### 7.12 Reagents subsystem

**Status: implemented (batch 10); seen in game once (batch 11)** — the first
hover of a recipe item showed no block, because the slot's feed predated the
sections and the fallback index waited on an API the Forever client lacks;
the reader is fixed, a feed with the sections has not been hovered yet. What a
recipe costs in
reagents, at the latest p05, next to the tooltip's own numbers — on a recipe
item (`Pattern: …`, anywhere the game shows one) from the tooltip's text, and
on a crafted item from the recipe book. It is a hexagonal island: the core
defines the ports, the adapters implement them, the composition root wires
them, and the tooltip adapter learns one generic seam. Switching it off is a
line key; deleting it is one folder, one file and one composition line;
swapping the mechanism is one new port implementation.

#### 7.12.1 Layout

```
Core/reagents/                      load order, as the TOC lists them
  rows.lua           Rows.build(set, context) -> AmdbTipRow[]
  book_source.lua    BookSource.new() - the source over section 5.13
  tooltip_source.lua TooltipSource.new({ resolver, useLabel }) - the source
                     over the recipe tooltip's text
  service.lua        the ports (AmdbReagentSource, AmdbReagentPrices), the set
                     shape, Reagents.new(deps) and Reagents.chain(resolvers),
                     which delegates to FeedNames.chain; binds rows.lua at load,
                     so it loads last
Shared, outside the island (SPEC 7.12.6, 7.13.3):
  Core/feed_names.lua    FeedNames.new() - the AmdbNameResolver over section 5.12,
                        and the AmdbNameResolver port itself; FeedNames.chain
  Adapters/item_index.lua
                        ItemIndex.newIndex({ store }) - the resolver over the
                        client's item cache; ItemIndex.useLabel() - the
                        client's "Use:" string
spec/reagents_rows_spec.lua, reagents_book_source_spec.lua,
    reagents_tooltip_source_spec.lua, reagents_service_spec.lua,
    tooltip_reagents_spec.lua (the adapter's side of the seam);
    feed_names_spec.lua, item_index_spec.lua (the shared parts)
```

Each file registers as `A.Core.Reagents.<Name>` and returns its table;
`Core/reagents/` is held to the empty game-global allowlist like every Core
file. Nothing outside the folder imports it; the only references by name are
the TOC block, the embedded addon table, and the wiring in the composition
root (§7.12.9).

#### 7.12.2 Ports

| Port | Contract | Implementations |
|---|---|---|
| `AmdbReagentSource` | `name: string`; `lookup(query: AmdbReagentQuery, market: AmdbMarket): AmdbRecipe\|nil` — the reagents of an item, or nothing. A source never raises for bad data: it answers nil. | `BookSource` (exact, the feed's `recipes`), `TooltipSource` (the text, resolved through an `AmdbNameResolver`) |
| `AmdbNameResolver` | `resolve(name: string, market: AmdbMarket): integer\|nil` — case-insensitive; the lowest id when several share a name. Declared with the feed's resolver, which the crates share (§7.13). | `FeedNames` (`Core/feed_names.lua`, over §5.12, pure), the item index (`Adapters/item_index.lua`, `C_Item.GetItemInfo`); chained by `FeedNames.chain` |
| `AmdbReagentPrices` | `latest(itemID: integer, market: AmdbMarket): integer\|nil` — the latest p05: `live.p05`, else `spans.d1.p05`, else `spans.d7.p05`. | a closure the composition root builds over the store (`Store:record`) |
| `AmdbReagentContributor` | what the tooltip adapter sees as `AmdbTipContributor` (§7.5.2): `resolve(itemID, lines, market) -> AmdbReagentSet\|nil` and `rows(set, context) -> AmdbTipRow[]\|nil`. | the service; the crates service answers the same port (§7.13) |

Shapes:

```lua
---@class AmdbReagentQuery
---@field itemID integer|nil      nil for a battle pet: every source answers nil
---@field lines string[]|nil      the owner tooltip's left column, blank lines included; nil when unknown

---@class AmdbReagent
---@field name string             as spelled
---@field qty integer             units per make, at least 1
---@field item integer|nil        the resolved id; nil: unpriced

---@class AmdbRecipe
---@field origin string           the source's name: "book" or "tooltip"
---@field crafted integer|nil     the output's item id
---@field craftedName string|nil  its display name as the tooltip spelled it
---@field makes integer           units one make yields; 1 when unknown
---@field reagents AmdbReagent[]  in the source's order

---@class AmdbReagentSet
---@field recipe AmdbRecipe
---@field prices table<integer, integer>  item id -> latest p05, the priced reagents only
---@field outputReference integer|nil     the crafted item's reference value per unit, when known
```

#### 7.12.3 The service

`Reagents.new({ sources = { { source = S, enabled = function() end }, ... },
prices = P, recordOf = function(itemID) end })` returns the contributor.
`resolve(itemID, lines, market)`:

1. `itemID == nil` → nil. A battle pet has no reagents.
2. Each enabled source in order, each under pcall: the first non-nil
   `AmdbRecipe` wins. The order is the composition root's: `BookSource`
   first (exact), `TooltipSource` second (heuristic). A source that raises is
   skipped for that call and reported once per session in bad, and asked
   again next time — a heuristic that fails on one tooltip must not go silent
   for the session.
3. Prices: `prices.latest(reagent.item, market)` per resolved reagent into
   `set.prices`; `recordOf(recipe.crafted)` → `set.outputReference =
   record:reference()`.
4. The set is returned. It carries everything the rows need, so the Shift
   rebuild never asks again (§7.5.2 step 6).

`rows(set, context)`: nil when `context.settings.lines.reagents` is off, else
`Rows.build(set, context)`. `resolve` reads no setting: the line toggle is
applied at render, so a toggle needs no new hook; the parser's own switch is
read by its `enabled` closure.

`Reagents.chain(resolvers)` — one `AmdbNameResolver` that asks its members in
order and answers the first id; it builds nothing until asked.

Cost: without a `Use:` line and without a book entry, `resolve` is one string
scan of at most about fifteen short lines and one table lookup. The resolver
chain and the prices run for recipe items and book outputs only.

#### 7.12.4 `TooltipSource` — the parser

Pure. Input: `query.lines` (nil → nil). `useLabel` is the client's `Use:`
string as the adapter read it (`USE_COLON` where the client has the global,
else the literal `Use:`).

The client lays a recipe item out as the crafted item's block, then the
trigger line, the reagent line and `Requires <profession> (<skill>)` — in
every recipe tooltip seen (Appendix A). A crafted item can carry a `Use:`
of its own above the trigger — a potion's effect — so the trigger is not
always the first `Use:` line. It is found two ways:

1. **By the layout.** Every `Use:` line in ascending order; the one whose
   next line is neither blank nor another `Use:` line and whose second next
   line reads as a skill requirement — whatever leads it, a number in
   parentheses ends it — is the trigger. That stands with no name resolving,
   so the reagents show by name, unpriced, on a feed without `names`.
2. **Failing that, by resolution.** The first `Use:` whose next line is not
   blank and whose pieces resolve at least once is the trigger. The layout is
   one client's; the resolution is not. If neither finds a trigger, the
   source answers nil — a line that merely follows `Use:` is not a recipe
   (`Requires Level 5` names nothing; a summon toy's `Use:` has no reagent
   line).

Then:

3. Pieces of the reagent line: split on `", "`. A piece `name (n)` is name
   and n; a piece without that suffix is a name with qty 1. Names are trimmed.
4. Resolution through the resolver, in order. A piece that resolves to
   nothing is merged with the next piece (`", "` rejoined) and tried again,
   until it resolves or the pieces end — a name with a comma inside survives.
   What follows the label is the trigger text.
5. The crafted item: the first non-blank line after the first blank line
   (line 3 of the dump in Appendix A — locale-independent); when that
   resolves to nothing, the trigger text's suffix after `Teaches you how to
   <verb> ` (English clients), trailing period dropped. `makes` is 1: the
   text does not say.
6. `origin = "tooltip"`.

Unresolved pieces stay in the recipe with `item = nil` and render unpriced.

#### 7.12.5 `BookSource`

`lookup`: `market.recipes[itemID]` — parsed at commit into `{ makes,
reagents = { { item, qty } ... } }` (§5.13) — becomes a recipe whose reagents
carry ids, not names: `item` is set, and `name` is `market.names[itemID]`
when the section has it, else the id as text. `crafted = itemID`, `origin =
"book"`. A book entry for an item that is not exported still answers: the
line is keyed by the crafted item, whatever the market lists.

#### 7.12.6 `FeedNames` and the game index

`FeedNames.new()` (`Core/feed_names.lua`) keeps one index per market, built on
first use from `market.names`: lower-cased name → lowest id. A market without
the section resolves nothing. It moved out of the island in batch 14, with
the resolver chain, when the crates came to share both (§7.13.3).

The item index (`Adapters/item_index.lua`) is the fallback resolver: the
composition root chains `FeedNames` first, the index second
(`FeedNames.chain`), and hands the chain to every contributor that reads a
tooltip's names. On its first miss for a market the adapter starts a
warm-up for that market's ids (`items` and `commodities`, minus the ids the
feed already named): every 250 ms, 40 ids through `C_Item.GetItemInfo(itemID)`
— the function both flavors document (the generated API documentation of
build 1.60.1.70790 has `GetItemInfo` and `GetItemInfoInstant` alone; there is
no `GetItemInfoByID` on the Forever client). It answers positionally, the
name first, and nothing for an item the client does not hold yet — a call
requests it — and `GET_ITEM_INFO_RECEIVED` (`itemID, success`) adds each
arriving name. `C_Timer.NewTicker` hands out a callback object (userdata in
game), kept as the ticker. One warm-up per market per session; a client
without `C_Item` gets an index that resolves nothing and starts nothing.

#### 7.12.7 Rows

Standard level — the section frame's one line, under the primary (§7.5.3);
alone under the header when the market has no record of the item:

```
 Reagents                   12g 54s -> +7g 46s  +59%  (p05 cost · 4 reagents · output 20g)
```

`money(Σ qty × p05)` over the priced reagents; the dim part reads `N of M
reagents` when some are unpriced; `output money(reference)` only when the
crafted item's reference is known, ` ×N` after it when one make yields more
than one. Once every reagent is priced and the output is known, the profit
follows the sum in the `Crafting` line's manner: ` -> ±money(profit)  ±N%`,
where `profit = makes × reference − Σ qty × p05` and the percent is the
return on the cost (`profit ÷ Σ qty × p05`, as the tracker's `/crafts` counts
its ROI; left out over a cost of zero). A loss reads in bad, a gain plain. It
is before the auction house's cut — the `Crafting` line's profit is after it,
and the addon does not know the tracker's `crafts.ah_cut_percent`. A profit
is never written over part of a cost: an unpriced reagent leaves the arrow
out.

Shift detail — the section frame's block:

```
 Reagents (p05)             12g 54s
   Bolt of Runecloth  ×7     7g
   Ironweb Spider Silk ×2   3g 20s
   Rugged Leather  ×4        2g 14s
   Rune Thread               20s
 Profit                     +7g 46s  +59%
 Crafts                     Runecloth Shoulders  20g
```

The recipe of Appendix A, prices illustrative. One line per reagent, two
spaces in, `name  ×qty` (`×qty` left out for one), right the latest p05 or
dim `—`. `Profit` — the amount and the percent of the standard line — under
the reagent lines, on the same terms; `Crafts` only for a recipe item whose
output resolved, ` ×N` after its name when one make yields more than one. A
collapsed owner renders neither level.

#### 7.12.8 Settings and command

`lines.reagents` — a line key after `craft`; `basic` turns it off, `standard`
on — and `reagentsTooltip` (default `true`), the parser's own switch, because
it is the heuristic. `/amdb reagents` prints the state: the line, the parser,
the primary market's `names` and `recipes` counts and the game index's size;
`/amdb reagents on|off` and `/amdb reagents tooltip on|off` set the two. The
panel lists the line among the others and a `Parse recipe tooltips` box.

#### 7.12.9 Composition, removal, swap

`bootstrap.lua`, inside `buildAdapters`, before the tooltip is built — the
name chain once, then every contributor over it:

```lua
local gameIndex = A.ItemIndex.newIndex({ store = A.store })
local chain = A.Core.FeedNames.chain({ A.Core.FeedNames.new(), gameIndex })
local R = A.Core.Reagents
local reagents = R.Service.new({
    sources = {
        { source = R.BookSource.new(), enabled = function() return true end },
        { source = R.TooltipSource.new({ resolver = chain, useLabel = A.ItemIndex.useLabel() }),
          enabled = function() return A.settings.reagentsTooltip end },
    },
    prices = function(itemID, market) return latestP05(market, itemID) end,
    recordOf = function(itemID) return A.store:record(itemID) end,
})
local crates = A.Core.Crates.Service.new({
    source = A.Core.Crates.Source.new({ resolver = chain, useLabel = A.ItemIndex.useLabel() }),
    prices = function(itemID, market) return latestP05(market, itemID) end,
})
Tooltip.new({ ..., contributors = { reagents, crates } })
```

`latestP05` is a small function of `bootstrap.lua`: the market's record of the
item, then `live.p05`, `d1.p05`, `d7.p05`, first found. A contributor that
cannot be built is reported in bad and the tooltip is built with the rest —
the house rule for every adapter.

**To switch it off:** `/amdb reagents off` (the line) or `/amdb reagents
tooltip off` (the parser alone).

**To remove it:** delete `Core/reagents/` and its specs, the TOC block, and
the reagents wiring in `bootstrap.lua`; drop the names from the compat lists
and the `reagents` / `reagentsTooltip` keys with their command and panel
lines. `Core/feed_names.lua` and `Adapters/item_index.lua` stay: the crates
resolve through them (§7.13). `Adapters/tooltip.lua` keeps its contributor
seam (`sections`): it is generic and a dozen lines long, and
`Adapters/tip_column.lua` is not the subsystem's. The feed's two sections may
stay: `Core/market.lua` loads them and nothing else reads them.

**To swap the mechanism:** implement `AmdbReagentSource` — a cache of
`C_TradeSkillUI.GetRecipeSchematic` answers, a bundled table, a third party's
crafting data — register it in `sources` ahead of or instead of the current
ones, and give it a switch if it is a heuristic. The contributor contract and
the rows do not change.

### 7.13 Crates subsystem

**Status: implemented (batch 14); not yet seen in game.** What a Waylaid
Crate costs to fill — the cheapest of the bundles its tooltip lists, each
bundle `qty × latest p05` — in a section frame of its own under the panel, for
a crate item anywhere the game shows one. It is the second island behind the
contributor port of §7.5.2, registered after the reagents, and it shares the
name resolver chain with them (§7.12.6): `Core/feed_names.lua` and
`Adapters/item_index.lua` moved out of the reagents island to become that
shared port. Deleting it is one folder and one composition block; switching
it off is a line key.

#### 7.13.1 Layout

```
Core/crates/                       load order, as the TOC lists them
  source.lua         Source.new({ resolver, useLabel }) - the parser
  rows.lua           Rows.build(set, context) -> AmdbTipRow[]
  service.lua        the ports (AmdbCrateSource, AmdbCrateNameResolver,
                     AmdbCratePrices), the set shape, Crates.new(deps);
                     binds rows.lua at load, so it loads last
spec/crates_source_spec.lua, crates_rows_spec.lua, crates_service_spec.lua,
    tooltip_crates_spec.lua (the adapter's side: both contributors together)
```

Each file registers as `A.Core.Crates.<Name>` and returns its table;
`Core/crates/` is held to the empty game-global allowlist like every Core
file. Nothing outside the folder imports it; the only references by name are
the TOC block, the embedded addon table, and the wiring in the composition
root (§7.12.9, where both contributors are built).

#### 7.13.2 Ports and shapes

| Port | Contract | Implementations |
|---|---|---|
| `AmdbCrateSource` | `name: string`; `lookup(query: AmdbCrateQuery, market: AmdbMarket): AmdbCrate\|nil` — the crate an item is, or nothing. Never raises for bad data. | `Source` (the tooltip's text, names resolved through an `AmdbCrateNameResolver`) |
| `AmdbCrateNameResolver` | `resolve(name: string, market: AmdbMarket): integer\|nil` — the reagents' `AmdbNameResolver` under its own name, so the island imports nothing of §7.12; the composition root hands both the same chain. | `FeedNames`, the item index (§7.12.6) |
| `AmdbCratePrices` | `latest(itemID: integer, market: AmdbMarket): integer\|nil` — the latest p05, as the reagents' prices. | the same closure the composition root builds for the reagents |

Shapes:

```
AmdbCrateBundle    { name, qty, item }     item nil: unpriced
AmdbCrate          { bundles }             in the tooltip's order, at least one
AmdbCrateSet       { crate, prices }       prices: item id -> latest p05, the priced bundles only
AmdbCrateQuery     { itemID, lines }
```

The service answers `AmdbTipContributor` (§7.5.2): `resolve(itemID, lines,
market) -> AmdbCrateSet|nil` and `rows(set, context) -> AmdbTipRow[]|nil`.

#### 7.13.3 The service

`Crates.new({ source, prices })`. `resolve`: a battle pet (no item id), no
market or no lines answer nil; the source is asked once with the query, and
every bundle whose item resolved is priced once through `prices.latest`.
`rows`: nil without a set or with `lines.crates` off; else `Rows.build`.
A source that raises is left to the adapter, which reports it once and
detaches the contributor — the reagents' service reports its own sources
because it has several behind switches; this one has the one.

Cost: without a `Use:` line, `lookup` is one string scan; the resolver runs
for crate items only.

#### 7.13.4 The parser

Pure. Input: `query.lines` (nil → nil). `useLabel` as the recipe parser reads
it (`USE_COLON` where the client has the global, else the literal `Use:`).

The client lays a crate out as the title, then one line — `Use: Fill the
crate with any bundle from the following list:` with a row a bundle after a
newline inside the same font string, `- <qty> <name>`, trailing spaces on some
rows — then `Requires Level N` (Appendix A). The trigger is structural:

1. Every `Use:` line in ascending order; the first with a bundle under it
   wins.
2. The rows after it: the rest of that line's own text split on newlines
   first, then the lines after it — so a client that lays the rows out one
   line each is read too. Each row is trimmed; a blank row is passed over; a
   row that is not `- <qty> <name>` ends the list, `Requires Level 20` in
   every crate seen. A count of zero is no bundle.
3. Each name resolves through the resolver as it is read; an unresolved one
   keeps its name and shows no price.

A recipe's `Use:` line names its reagents a different way (a comma list, no
rows), so a recipe resolves nothing here, and a crate's rows resolve nothing
in the recipe parser; a spec pins both. Nothing is keyed on "crate" or
"bundle".

#### 7.13.5 Rows

Standard level — the section frame's one line:

```
 Crate                      62g 50s  (20 Thick Leather · cheapest of 3 · p05)
```

`money(min over the priced bundles of qty × p05)`; the dim part names the
cheapest bundle as the tooltip spells it, `cheapest of N` over the priced
ones, `K unpriced` when some are not, and `p05`. Only a priced bundle can be
the cheapest — one the market never priced is not for sale; a tie keeps the
first. Nothing priced: dim `unpriced  (N bundles · p05)`. There is no profit:
a filled crate binds to the player.

Shift detail — the section frame's block:

```
 Crate bundles (p05)        cheapest  62g 50s
   40 Runecloth             1g 20s  ×40  48g
   20 Thick Leather         3g 10s  ×20  62g 50s
   10 Gold Bar              150g  ×10  1500g
 Cheapest                   20 Thick Leather  62g 50s
```

The captures' bundles, prices illustrative. One line per bundle: `qty name`
two spaces in, right the unit price, dim `×qty`, the cost — the cheapest's
cost in good, the only color on the block. `Cheapest` names it again with its
cost, as `Crafts` names a recipe's output. An unpriced bundle shows a dim
`—`; with nothing priced the header says `unpriced` and there is no
`Cheapest` line. A collapsed owner gets nothing, and the `crates` line key
reaches the block through the service.

#### 7.13.6 Settings, composition, removal

Line key `crates`, default on, in `LINE_KEYS` after `reagents`: `/amdb crates
on|off`, the panel's `Crates` box, the presets and `/amdb lines` all reach
it. There is no parser switch: the parser is the only source.

Composition is in §7.12.9: one chain, the reagents, then the crates, both
into `Tooltip.new({ contributors = { reagents, crates } })`. A crate is a
second section; the column holds two, so a third contributor would be left
out from the last until `TipColumn.MAX_SECTIONS` and the two named frames grow
(§7.5.3).

**To remove it:** delete `Core/crates/` and its specs, the TOC block, and the
crates block in `bootstrap.lua`; drop the `crates` key with its panel line.
The name chain stays with the reagents. **To swap the mechanism:** implement
`AmdbCrateSource` — a bundled table of crate ids, a server's data — and hand
it to the service instead.

## 8. Sniper migration

Repository `Riketta/AuctiMogger`. The sniper keeps its live tail, its deals
ring and its seen marks. Everything that stored tracker data moves out.

**Batch 7 — read the database** (done in `Riketta/AuctiMogger`)

- TOC: `## OptionalDeps: AuctiMoggerDatabase`.
- `ports/outbound.lua`: the read-only `MarketDatabasePort` with
  `entry(keyString) -> { itemID, spans, generatedAt } | nil` and
  `describe() -> { loaded, market, ageSeconds }`. `MarketDataPort` lost
  `beginSnapshot`, `commitSnapshot` and `upsertMetrics`: the store's one
  write path is the live tail.
- `adapters/outbound/market_database.lua`: the only reader of the
  `AuctiMoggerDatabase` global. One `GetMarketInfo` per key string, cached
  (an unknown key is remembered too) and dropped on every `OnUpdate`. A pet
  key reads its species (`opts.species`); any other key reads its item id,
  so a variant pin reads the same record as the base key. Each call runs
  under pcall: a lookup that raises costs that lookup and is reported once
  per session. An addon present but not answering the four functions the
  adapter calls is treated as absent and said so once at login; an addon
  that loads late is bound by the first lookup.
- `adapters/outbound/history_db.lua`: the `market` map and its three write
  methods are gone; `trackerEvidence` reads the port. The valuation tiers
  and the 24-hour ceiling are unchanged, and they stay the reader's: the
  adapter applies no staleness rule of its own, and an old entry still shows
  its spans on the display paths while the valuation ignores it. A future
  stamp is no evidence for the sniper, even inside the database's
  five-minute tolerance. `invalidate()` drops the valuation memos; the
  composition root wires it to the adapter's `onInvalidate`.
- Deleted `domain/rest_ingestor.lua`, `adapters/inbound/tracker_feed.lua`,
  the `AuctiMoggerTracker/` folder and their specs. CI packages the one
  addon folder that remains and checks its TOC alone.
- `bootstrap.lua`: the ingestor, the feed adapter, `ingestAndLog`,
  `IngestTrackerFeed` and the re-ingest on list change are gone. So are the
  `/am ingest` command, which had nothing left to call, and the console
  adapter's never-wired `onSnipeListChanged` hook, which existed for the
  re-ingest.
- The sniper's own SavedVariables global `AuctiMoggerDB`: schema version 3.
  A version 2 blob migrates in place — `market`, `snapshots` and
  `counters.restKeysIngested` drop; the deals, resets, seen and observed
  marks and the live tail are kept. Any other version is wiped, as before.
- `status().market` became `status().database = { loaded, market, ageSeconds }`
  (the core's optional `database` dependency); the live-tail counters it
  carried moved to `status().live`. `/am status` and the Session tab name
  the primary market and its age, or say the database is not loaded.
- The sniper's SPEC.md, AGENTS.md (rule 2: one write path) and README are
  updated.

**Batch 8 — remove the sniper's tooltip** (done in `Riketta/AuctiMogger`)

- Deleted `ui/item_tooltip.lua` and its spec, with the Session-tab "Item tips"
  button, the `/am tooltip` command and the GUI's `itemTooltip` dependency;
  the `AuctiMoggerUI` class lost its `itemTooltip` field.
- `bootstrap.lua` prunes the obsolete `AuctiMoggerUI.itemTooltip` key as soon
  as the SavedVariables are anchored, so a blob saved by the previous build
  stops carrying it at the next logout. Nothing else reads the key.
- The compat manifest lost the four surfaces only the tooltip used:
  `issecretvalue` (optional globals), `TooltipDataProcessor` and
  `ItemRefTooltip` (GUI-deferred) and `MODIFIER_STATE_CHANGED` (optional
  events). `GameTooltip` and `IsShiftKeyDown` stay listed: the GUI's own
  hover tooltips and the list tab's shift-click use them. The lint and type
  allowlists (`.luacheckrc`, `.luarc.json`) lost the same three names, and
  the compat spec's "tooltip surface is deferred, never GUI-gating" test
  left with the surface.
- The item-detail popup is now the sniper's one display path for an old
  entry's spans.
- The sniper's SPEC.md, AGENTS.md and README are updated; the README's
  install step names the database addon as the source of item tooltips.

## 9. Quality gates

**Tracker (Rust)** — unchanged: nightly `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace`, `cargo deny check`. The golden-fixture test joins
them.

**Addon (Lua)** — every gate scoped to `addon/`, because the tree also holds
Lua these gates must not judge: foreign copies and probes in the gitignored
`target/` (`scripts/verify_feed.lua`, the one tracked Lua file outside the
addon, was deleted in batch 2):

```sh
stylua --check addon
(cd addon && luacheck .)   # luacheck reads .luacheckrc only from the current directory
(cd addon && busted --verbose)
lua addon/scripts/check_toc.lua addon/AuctiMoggerDatabase/AuctiMoggerDatabase.toc
lua addon/scripts/check_compat.lua
lua-language-server --check=addon --checklevel=Warning > ./addon/lls.log 2>&1
lua addon/scripts/assert_lls_clean.lua ./addon/lls.log
```

- Pins: Lua 5.1, luacheck 1.2.0, busted 2.2.0, StyLua 2.6.0,
  lua-language-server 3.19.1 — the same as the sniper repository.
- `addon/scripts/bootstrap-tools.sh` downloads StyLua and LuaLS into the
  gitignored `tools/`; `addon/scripts/ci_local.sh` runs everything, with the
  Unix gates in WSL.
- `addon/.styluaignore` exempts the generated `Market*.lua` slots: their record
  lines are longer than 120 columns by design. Their luacheck rule lifts the
  line-length limit for the same reason.
- `.luarc.json` ignores the tool tree with `workspace.ignoreDir` (3.19.1 has
  no `ignore` key); the `.gitignore` line `/addon/tools/` covers the checker
  as well.
- `addon/scripts/run_tests.lua` is a plain-Lua harness with the busted API, for
  a machine without rocks. CI uses the real tools.
- CI: a new `addon` job on `ubuntu-latest` with the same pins; the `docker`
  job then needs `linux` **and** `addon`.
- `scripts/check_compat.lua` keeps `NON_EVENT_LITERALS`, the upper-case
  constants that are not events (`ANCHOR_NONE`, `ANCHOR_CURSOR`, `SLASH_AMDB1`,
  `SLASH_AMDB2`): a new one is listed there with its reason, never in the
  event tiers.
- The reagents subsystem's game surface joins the three lists in the change
  that uses it (§7.12): `C_Item.GetItemInfo`, `C_TooltipInfo`
  (`GetHyperlink`, the script path's lines), `C_Timer` and `USE_COLON` as
  optional globals; `GET_ITEM_INFO_RECEIVED` as an optional event.
  `Core/reagents/` is held to the empty allowlist like the rest of `Core/`.
- A game API's name, signature or return shape is read from the client's
  generated API documentation (`Blizzard_APIDocumentationGenerated`) and its
  own call sites before an adapter uses it, never from memory: the first
  in-game pass of the reagents found the index keyed on a
  `C_Item.GetItemInfoByID` the Forever client does not have, and reading a
  table where the client answers positionally (§11, batch 11). The spec's
  fake takes the documented shape.

## 10. Test plan

**Rust**

- `pack.rs`: varint and zigzag round-trips at 0, 127, 128, 2^32 and the
  maximum; the documented byte layout; text vectors pinned against the Lua
  prototype; alphabet membership; padding; non-minimal and over-long varints.
- `record.rs`: encode → decode round-trip over 2^19 flag combinations and over
  every span set with every span flag; both signs, both saturations, a present
  zero; the wire layout written field by field. Malformed inputs are errors,
  never panics: every proper prefix of a record, every one-symbol mutation of
  a full record, and every text of up to three symbols (266 304 of them).
- `feed.rs`: the documented carrier text, table and key order, ASCII escaping,
  every refusal, and the twin's nulls, omissions and key order.
- Golden fixtures byte-stable (§5.11).
- `DatabaseExportService`: group attachment rules, pet pooling, rank and
  craft selection, entries without spans omitted, deterministic order; the
  date of the last listing off the snapshot, then the fold, then absent; the
  live `p05` off the stored summary, and none for a summary without one.
- Store: `p05` at ingest by nearest rank (21 listings → the second cheapest,
  20 → the floor), with and without a quantity sum; a pre-column row heals on
  the first `floors()` and `floor()` read with every other field unchanged,
  once; a fresh database has the column and its index; an old-shape v11 file
  gains the column and heals.
- Opportunity scan: a today-row dates the last listing without entering the
  lows, and `low_rank` still ignores today.
- Scheduler: scans refresh before the feed publishes.
- Feed routes: a version 3 carrier and twin left on disk are not served (404
  with the reason), nor a carrier of another version or market, nor a truncated
  one; the next cycle's files are served again.
- Addon bundle: the embedded table matches the folder in both directions,
  byte for byte; every file the TOC loads is embedded; the TOC's version is
  the addon's `VERSION`; the manifest carries each file's hash and size, and
  the sync's own client parses it back.
- `addon-sync`: slot assignment (explicit placements first, the tracker's
  order, a repeated target, conflicting claims, no free slot); carrier
  verification (every refusal of §6.7, and the renderer's string escapes read
  back); the service over in-memory ports (a fresh install, an unchanged
  run, a changed and a failed file, a filled slot, markets, a dry run, the
  switches, a manifest of another feed version); the wire decoders, the
  download hash, the folder; a carrier rendered by the real codec through
  the verifier; the routes; and one sync against a live loopback router.
- Dashboard: the feed section links the addon manifest.
- `feed.rs`, the two sections (batch 9): rendered after the records with
  their guard lines, ascending keys, names escaped as header strings are,
  `*makes` only when it is not 1; a non-ascending key and a key twice
  refused in either section; the twin's two keys and their order; an empty
  section renders nothing, not even its guard line, while the twin still
  carries both keys (`{}` and `[]`).
- `DatabaseExportService`, the two sections: names from one batched port
  call over the exported ids only, a record without a catalog name left
  out; the first ranked recipe per output; `ExportOptions.reagents = false`
  empties both. Config: `[export].reagents` parses, defaults to `true`, a
  typo in the key is refused like every other.
- Addon bundle: the five `Core/reagents/` files and the adapter are embedded
  (the drift test of §6.7 fails until they are).

**Lua**

- `pack`, `record`: every field, every absence, malformed and truncated
  records, wrong padding; a listing without a `p05`; both orphan flags
  refused in the Rust decoder's order.
- Golden trio (§5.11).
- `market`: version gate, future rejection, stale flag, duplicate target,
  slot order, primary binding, default category, update callbacks.
- `settings`: defaults, strict coercion both ways, presets, the coin switch.
- `panel_rows`: the row order of §7.8; every optional line and every preset of
  the settings module has its row, named and explained; the switch, Shift
  detail and the coin icons read as off unless literally on; the market row
  and the status line; the height.
- `format`, `resolve`, `anchor`: table tests; for `format` also the coin
  renderer — what it is handed, the sign, zero, junk, a renderer that raises
  or answers no string, and clearing it.
- `tooltip_lines`: one test per line for shown and omitted, Shift detail,
  collapsed owner, each toggle; both samples of §7.6 line for line; `Live p05`
  under the floor, absent for an older summary, not in the Shift detail.
- `extra_tip`: creation (the primary named and clamped, a section named and
  not), the owner set on every show, the rows, placement in pixels and again
  on demand, `place` deciding by a given width and answering the side, the
  reads in pixels, `stack`, secret and unreadable layout, the sparkline.
- `tip_column`: a frame per part, the primary beside the owner; the sections
  stacked under it, each on the frame before it; above it when the screen's
  bottom is near; the farthest down when neither side has room, and back when
  one has, rendered anew; the side from the widest frame; every frame down
  together; nothing while down; below and all of it when the screen's edges
  cannot be read.
- `anchor`: the side decision and its `SetPoint` arguments; the fit — below,
  above, the side with more room, none, the edge itself, rooms and heights
  that cannot be read, no sections — and the stack's `SetPoint` arguments.
- `market_files`: the golden carrier loaded through a fake `...` and decoded by
  the real decoder; malformed header; unclosed builder; dropped records; the
  report sink; the clock; a version 3 feed in a slot (reported in bad with its
  version, the global left alone, nothing without one).
- `compat`: the manifest tiers, a fallback per optional entry, `check()`.
- `bootstrap`: the status line, the login flow and the SavedVariables lifecycle
  through a stubbed frame, and the panel's three outcomes at the login; a
  version 3 feed in a slot is printed once, in bad, after the status line.
- `tooltip`: registration on both paths (never both), lifecycle (shown at
  once, before the owner's own show; hidden on clear and on hide; item data of
  another tooltip ignored; placed again on the owner's show and resize), Shift
  rebuild, secret values, busy guard, errors reported once.
- `options`: every command of §7.7, the write-back after each change, and
  what `status` says without a feed; `coins` with and without
  `GetMoneyString`, and `syncCoins` following the setting.
- `panel` (a spec of its own): the registration against a recording Settings
  API, and the three ways it is left out; one control per row; what a click
  does; the refresh in place and the tick; a replaced row; the picker's menu
  and its click-cycle; the hover help; a refresh that fails; the coin
  checkbox, which comes back off on a client without the API.
- `public_api`: fresh tables per call, `GetAuctionBuyout` chaining, absent
  addon data, the documented field set of `GetMarketInfo` (31 fields),
  `p05Now` present and absent.
- `market`, the two sections (batch 10): a malformed `names` or `recipes`
  entry dropped and reported with the count, the rest kept; a carrier with
  the guard lines and no entries; a carrier without them.
- `reagents_tooltip_source`: the dump of Appendix A as a fixture — the `Use:`
  line found, the reagent line read (`name (n)`, a bare name is one), the
  crafted item from line 3 and, failing that, from the trigger suffix; the
  potion dump of Appendix A, whose crafted item carries a `Use:` of its own
  above the recipe's: the reagents read after the second, `Requires Level 5`
  passed over, and read by name with nothing resolving; the layout winning
  over a crafted item's `Use:` whose next line happens to resolve; a recipe
  without a reagent line; a `Use:` whose next line names nothing passed over
  even when a later one resolves; no `Use:` line; a `Use:` line with no
  reagent line (a summon toy); a name with a comma inside merged with the
  next piece; a piece resolving to nothing kept unpriced; nothing at all
  when no piece resolves.
- `reagents_book_source`: a recipe line parsed (`id:qty`, `*makes`), names
  filled from the section or shown as ids, nothing for an item the section
  lacks, an entry whose output is not exported still answering.
- `feed_names` (was `reagents_feed_names`): case-insensitive, the lowest id on
  a tie, the index built once per market, nothing for a market without the
  section.
- `reagents_service`: the sources in order behind their switches, the first
  answer winning; a source that raises skipped for the call, reported once
  and asked again; the price chain through the injected `prices`; `rows`
  nil with the line off; `chain` answering the first id.
- `reagents_rows`: the standard line and the Shift block of §7.12.7 line for
  line; an unpriced reagent (`N of M`), a missing output, `makes` scaling
  the output and said as `×N`; the profit and its percent over a fully
  priced recipe, a loss in bad, no percent over a cost of zero, no profit
  over a part of the cost; the Shift block's `Profit` row under the reagent
  lines; a collapsed context answering nothing.
- `item_index` (was `reagents_game`): the index built lazily over the market's ids through a
  fake `C_Item.GetItemInfo` shaped as the client documents it (positional,
  nothing for an item it does not hold, and no `GetItemInfoByID` at all),
  uncached ids requested in throttled batches, names filled in on
  `GET_ITEM_INFO_RECEIVED`, one warm-up per market, nothing at all on a
  client without `C_Item` or a timer, a ticker kept when the client hands
  out an object; `useLabel` reading `USE_COLON` where present and the literal
  otherwise.
- `tooltip`: with a contributor, the hook asks it once with the payload's
  lines and keeps the answer; its rows fill a section frame of their own
  stacked under the primary, the primary's rows unchanged; the Shift rebuild
  and the Ctrl release render the kept answer without asking again, the
  column going down and up as one; a collapsed owner gets no section frame;
  an item without a record gets the section alone under the header, in the
  primary frame — nothing alone without an answer — and the real service
  over a never-listed recipe item prices its named reagent and shows no
  output; a contributor that raises is reported once and detached; without
  one, nothing changes.
- `crates_source`: the two captures of Appendix A read out of the `Use:`
  line's own text, trimmed, in order; a list laid out one line each; blank
  rows passed over and the list ended at the first other row; the first
  `Use:` line with a bundle under it; nothing for a recipe, a `Use:` without
  rows or other text; a count of zero; nothing without lines, a market or a
  query; the client's label and the literal.
- `crates_rows`: the standard line with the cheapest and its cost, the
  unpriced counted, `unpriced` when nothing is priced, a tie to the first;
  the Shift block, the cheapest's cost the only color, an unpriced bundle a
  dash, no `Cheapest` line without a price; nothing for a collapsed owner.
- `crates_service`: asked once with the item and the lines, every resolved
  bundle priced once; nothing for a battle pet, without a market, without an
  answer; rows at the context's level, none with the line off or without a set.
- `tooltip_crates`: both real services over the golden carrier, in order — a
  crate alone under the header for an item without a record, and no reagent
  row; a recipe's reagents and no crate; an item both answer, a section each
  in the order of priority, stacked; the line off; a third contributor left
  out and reported once; one that raises detached while the other goes on.
- `settings`, `panel_rows`, `options`: the `reagents` line key in the
  presets and in `lines`; `reagentsTooltip` off unless literally off; the
  new checkbox; `/amdb reagents` and its three forms.

**Sniper (batch 7, in its own repository)**

- `market_database`: inert without the addon; item, variant and pet keys;
  one lookup per key string, unknown keys included; the cache drops on
  `OnUpdate`; `describe()`; a raising API costs one lookup and is reported
  once; a malformed answer; an addon that does not answer the API; a late
  load; a key that names no item.
- `history_db` (v3): every tracker-tier case through a fake
  `MarketDatabasePort` — fresh, degraded, past 12 h, past 24 h, d7-only, the
  slow-window sale rate, variant and pet keys, the rollup blend, a key never
  observed — plus `invalidate()`, the v2 migration, the reset of any other
  version and `stats`.
- `core`, `gui`, `adapters`: `status().live` and `status().database`, the
  Session-tab line both ways, `/am status`.
- A cross-repository check run for batch 7 and not committed: the real addon
  loaded from `fixtures/database_v4.lua`, read through the real sniper
  adapter and history store — every record equal to the oracle, the
  valuations and the evidence ceiling on real numbers.

**Sniper (batch 8, in its own repository)**

- The full suite without the tooltip: its eleven specs are gone, and
  `compat_spec` keeps the manifest tiers without the tooltip's own test.
- The prune of `AuctiMoggerUI.itemTooltip` has no spec: `bootstrap.lua` does
  not load under busted. In-game step 8 covers it.

**In game** (owner, on Forever, `/console scriptErrors 1`)

1. Install the addon folder; copy one carrier over `Market1.lua`; add two more
   markets; `/reload`. Check the status line.
2. Hover: a bag item, a chat link, an auction-house browse row, a commodity
   row, an item without data, a pet cage, a battle-pet link. A recipe item or a
   crafted item: the reagent block in a frame of its own under the panel, its
   line in the panel's font, the arrow between cost and profit an arrow of
   text.
3. Press and release Shift while hovering. Hold Ctrl: the frame goes down and
   comes back on release, at the level Shift says then; with both Ctrl keys
   down, the first release changes nothing. Run `/amdb basic`, `/amdb standard`
   and each line toggle. `/amdb off`, `/amdb on`. Hover a listed item:
   `Live p05` sits right under `Min buyout`. Hover an item that is not
   listed: `Min buyout` says `not listed` and `Last listed` says how long ago.
   `/amdb coins on`: prices read as coin icons in the tooltip and in
   `/amdb decode`; `/amdb coins off`.
4. `/amdb market <id>`: cross-market lines follow.
5. Hover a bag item during combat: no blocked-action errors.
6. Narrow the window so the column flips to the left side, sections included.
   Hover near the screen's bottom with Shift: the sections stack above the
   panel; where neither side has room, the farthest is left out, and it comes
   back when the owner moves.
7. Interface → AddOns → AuctiMogger Database: hover a control for its help;
   toggle a line, a preset, the master switch, Shift detail and the market;
   make the same changes through `/amdb` with the window closed and reopen
   it; then close the window with Esc and confirm Log Out and Exit still work.
8. Sniper: `/am status` and the Session tab show the database's market and
   age; tracked items value on `tracker-d1`; a deal still arms; settings and
   the snipe list survive `/reload`; with the database addon disabled the
   sniper still values on its live tail and says the database is not loaded.
   No **Item tips** button on the Session tab, `/am tooltip` prints the
   usage, a hovered item shows the database addon's market block alone (no
   second, inline block), and after a logout `AuctiMoggerUI.itemTooltip` is
   gone from the SavedVariables.
9. Hover a recipe item in the auction house (a `Pattern: …`): with Shift the
   `Reagents (p05)` block names every reagent with its latest p05 and `Crafts`
   names the output with its market value; without Shift one `Reagents`
   line — either in a frame of its own under the panel. Hover the output
   itself: the book's block, under the panel. A bind-on-pickup recipe in the
   bags, or a recipe link in chat the market never listed: the block alone
   under the header, the market and its age in it. Hover a Waylaid Crate, in
   the auction house or the bags: the `Crate` line names the cheapest bundle
   and its cost in a frame of its own; with Shift every bundle and the
   cheapest in green; `/amdb crates off` removes it. `/amdb reagents`: the counts; `/amdb reagents tooltip off`: recipe
   items show nothing, the output in the book still does; `/amdb reagents
   off`: nothing anywhere. A recipe with a reagent the feed never saw: its
   name without a price, `N of M`. A bag item, a chat link and a mail item:
   the same block on each.
9. Retail client, if available: steps 1–3 and 7.

## 11. Batches and steps

Each batch ends with every gate green and one commit in its repository.

### Batch 1 — tracker: record codec and golden fixtures (additive)

1. Domain types of §6.1, documented.
2. `pack.rs` and `record.rs` with their unit tests.
3. Carrier and JSON renderers as pure functions over `DatabaseSnapshot`.
4. Golden-fixture test; generate and commit the three fixture files.
5. Gates. v3 still publishes.

Done when the fixtures are committed and the Rust gates pass.

**Status: done.** It also closed two gaps this spec had in §5: `floor` and
`floorQty` now ride under the `listed` flag (a record seen today and gone has
no floor to carry), and the `value` group gained a flag word for
`soldMedian14` and `trendBp`.

### Batch 2 — tracker: v4 export, publish, serve; delete v3

1. Facts accessor on `OpportunityService`.
2. `DatabaseExportService` (§6.3) and its tests.
3. Wire `AppState`, composition root and CLI.
4. `run_pass` ordering (§6.4).
5. Routes (§6.5); remove slim feed and its cache.
6. Delete v3 (§6.8).
7. Docs (§6.9).
8. Local check against the dev database: file size per market, publish time,
   decode with Lua 5.1 and compare against `feed.json`.

Done when a generated carrier is at most about 3 MB per market and decodes
losslessly.

**Status: done.** Measured on the live `forever-eu-pvp-alliance` market
(7,570 records, 29,916 span blocks; see the note below):

| Quantity | Value |
|---|---|
| Carrier | 1,888,151 bytes — about 250 per record, the largest record line 342 |
| JSON twin | 19.1 MB (pretty-printed, decoded) |
| Lua 5.1.5 load of the carrier | 17–20 ms |
| Lua 5.1.5 decode | every record field-for-field equal to `feed.json` |
| Export | about 11 s for a market's first export, about 2 s afterwards |

The development machine held no usable database (its copy predates the
v2 sighting schema), so the store was seeded from the market's real
`/api/history?days=30` day rows — every fold, the daily lows and the listing
counts are the live ones; the ledger and the live snapshot's quantities are
synthetic. On a real ledger far fewer records carry sold evidence. The
carrier was checked by a Lua 5.1 decoder written for the check and kept only
in the gitignored `target/` (`verify_v4.lua`);
the addon's own decoder (batch 3) is held to the golden trio instead.

It also settled four details this section had left open: the facts accessor
exposes no ledger recency (no field reads it); `basis_points` and
`saturate_u16` live in the core; the scan's daily lows are ordered by day,
oldest first, as the sparkline reads them; and §5.4 now spells out how a
negative zigzag code decodes.

### Batch 3 — addon core, specs, gates, CI

1. Folder, TOC, slot placeholders.
2. `Core/pack.lua`, `Core/record.lua`, `Core/market.lua`, `Core/settings.lua`,
   `Core/format.lua`, `Core/resolve.lua`.
3. `Adapters/market_files.lua`, `Adapters/compat.lua`,
   `Adapters/public_api.lua`, a first `bootstrap.lua` with the status line.
4. Specs: pack, record, golden trio, market, settings, format, resolve,
   public API, market files.
5. Lint and type configs; `addon/scripts/*`; CI `addon` job; docker `needs`.

After batch 2 the repository holds no other hand-written Lua (the two `.lua`
golden fixtures are Rust test outputs and stay outside the addon's gates), so
the gates cover every addon file.

Done when every Lua gate passes locally and in CI.

**Status: done.** Every §9 gate is green through
`addon/scripts/ci_local.sh` (574 tests); the CI `addon` job first runs with
this commit. Measured under Lua 5.1.5 on batch 2's live
`forever-eu-pvp-alliance` carrier (7,570 records, 1.89 MB):

| Quantity | Value |
|---|---|
| Load of the addon files before the slots | about 4 ms |
| Slot file: compile, validate and decode every record | 276 ms, 0 dropped |
| `Store:record` | about 32 µs, as §7.3.2 assumed |

The Lua decoder was also diffed once against the Rust decoder, in a throwaway
harness kept only in `target/`: 693,232 texts (every text up to three symbols,
every prefix and single-symbol mutation of ten records, random byte streams,
boundary records). Same verdict on every input, same message on every refusal,
identical fields on all 152,464 accepted records, and every accepted text
re-encodes to itself.

It also settled details this spec had left open:

- The module header is `local _, A = ...` unless the addon name is read, and
  specs load modules through the loader rather than `require` (§7.2).
- A TOC line arrives with the file it loads (§7.1).
- luacheck must run from `addon/`, generated slots are exempt from StyLua and
  the line-length limit, and LuaLS ignores the tool tree through
  `workspace.ignoreDir` (§9).
- Every commit takes a slot number, a rejected one included; a replaced market
  keeps its later slot; `setPrimary` fires the update callbacks (§5.9, §7.3.2).
- A carrier's `target` must match the tracker's id grammar (§5.2).
- An `evidence` or `position` group announced with a zero flag word is refused
  by both decoders, so every accepted text is an encoder's output (§5.4).
- The reader's methods take the field name, and `supplyUnbounded()` names the
  unbounded-supply rule of §5.8 (§7.3).
- The report sink's surface and the `PLAYER_LOGIN` half of the bootstrap (§7.4).

### Batch 4 — addon tooltip

1. `Core/anchor.lua`, `Core/tooltip_lines.lua`.
2. `Adapters/extra_tip.lua`, `Adapters/tooltip.lua`.
3. `Adapters/options.lua` slash command; SavedVariables.
4. The five TOC lines of §7.1, with their files.
5. Specs. In-game validation (§10): steps 2 to 6 are the owner's and were not
   run for this batch.

Done when every gate is green and the tooltip shows the sample of §7.6.

**Status: done.** Every §9 gate is green through `addon/scripts/ci_local.sh`
(795 tests). It also settled details this spec had left open:

- The two samples of §7.6 are pinned line for line by specs built from the
  §5.10 record; their numbers now agree with it and with each other (the
  header and `Snapshots` ages, the `Sold` and `Supply` figures, the other
  markets' prices).
- A header badge and the `Snapshots` line read the record's own stamp
  (§7.5.4).
- The sale-rate label names the window it shows, and the fortnight's counts
  stand only beside the 14-day rate (§7.6).
- The sparkline hangs on its row's own font string, not on the frame's bottom:
  its row is not always the last line (§7.4).
- The id in the footer and in `decode` prints ungrouped (§7.6, §7.7).
- `A.SayNow` (§7.4) and `Format.ageColor` (§7.3).
- A Core module binds `Core/settings.lua` under its own name, and a class
  annotation sits directly above its table (§7.2).
- The `SLASH_` globals set by name are curated non-events for the compat guard
  (§9).
- A login that no `ADDON_LOADED` preceded loads the settings itself (§7.4).

### Batch 5 — addon options panel

`Settings` panel rows of §7.8, on the options adapter batch 4 created; spec
for the row model.

Done when every gate is green and the panel shows the rows of §7.8.

**Status: done.** Every §9 gate is green through `addon/scripts/ci_local.sh`
(847 tests). In-game validation (§10), step 7, is the owner's and was not run
for this batch. It also settled details this spec had left open:

- The panel is a canvas of our own controls, and the row model is a Core
  module of its own, `Core/panel_rows.lua` (§7.3): the labels and the hover
  help live next to the settings module's line keys and presets, and a spec
  holds every line and every preset to its row.
- The frame carries no script on the Settings window's open or close path. A
  shown frame refreshes on its own `OnUpdate`, at most once a second, and
  every `apply` refreshes it at once (§7.8).
- The command and the panel share one `apply` method per change (§7.7).
- The primary-market picker is the client's menu where `MenuUtil` exists and
  a click-cycle otherwise; `MenuUtil` joined the optional globals with its
  fallback sentence (§7.4).
- The status line of §7.11 is the panel's last row: the bootstrap hands its
  composer to the options as the dependency `statusLine`.
- A dependency is never named like a method of the object that holds it
  (§7.2).
- `ANCHOR_CURSOR` is a curated non-event literal of the compat guard (§9).
- Two specs are new, `panel_rows_spec.lua` and `panel_spec.lua` (§10).

### Batch 6 — tracker: addon bundle and sync

1. `addon_bundle.rs` with the drift test.
2. The two addon routes; OpenAPI.
3. `addon-sync` command (§6.7) with unit tests for placement and verification.
4. Release workflow attaches the addon zip.
5. README.

**Status: done.** Every §9 gate is green: nightly `fmt --check`, clippy with
`-D warnings` over all targets, `cargo test --workspace` and
`cargo deny check`. The command was also run by hand against a local `serve`
(a fresh install of the 23 files, a slot pinned with `--market`, a dry run,
and unpublished markets reported as failures). It also settled details this
spec had left open:

- The file route is a wildcard: axum's `{*path}` on the router, `{path}` in
  the OpenAPI document; the drift test normalizes the two spellings (§6.5).
- The manifest's `version` is the addon's own, read from its TOC, and a test
  pins it to the addon's `A.VERSION` (§6.7).
- A slot's placeholder is written only where the slot is empty, so the addon
  step never replaces a market; slots no run claims are left as they are.
- Verification mirrors the addon's header rules: the closing line, the
  target grammar, a non-empty tracker version and the clock skew join the
  version and the market (§6.7).
- The sync is a core service over two ports, `TrackerAddonPort` and
  `AddonFolderPort`; its errors are `SyncError`; the tracker validates a
  download against its manifest entry before the service ever sees it.
- The addons directory is never created, a market without a free slot is a
  failure of the run, and a target list that cannot be read does not undo
  the addon step.
- The release job waits for the addon gates, and the Docker build context
  keeps only the deployable addon folder.

### Batch 7 — sniper reads the database (§8)

**Status: done**, in `Riketta/AuctiMogger`: every gate of that repository is
green through its own `scripts/ci_local.sh` (839 tests). In-game validation
(§10, step 8) is the owner's and was not run. It also settled details this
spec had left open:

- The live-tail counters `status().market` carried stay in view as
  `status().live`; only the database section is new (§8).
- The adapter applies no staleness rule of its own: one `GetMarketInfo`
  answers the item id, the spans and the market's stamp, where `GetSpans`
  would have needed a second call for the stamp, and the evidence ceiling
  stays where it was — in the history store's `trackerEvidence`.
- A key the database does not know is cached like a known one, an addon that
  loads after the sniper is bound by the first lookup, and every API call
  is pcall'd with one report per session (§8).
- `/am ingest` and the console adapter's ingest hook left with this batch,
  not the next.
- The store's schema v2 → v3 is its first in-place migration; every other
  version is still wiped.

### Batch 8 — sniper tooltip removal and cleanup (§8)

**Status: done**, in `Riketta/AuctiMogger`: every gate of that repository is
green through its own `scripts/ci_local.sh` (827 tests — the tooltip's eleven
and the compat manifest's one left with the code). In-game validation (§10,
step 8) is the owner's and was not run. It also settled a detail this spec
had left open:

- "Pruned on load" is one line in the composition root, written through the
  SavedVariables global rather than its typed alias, so the class carries no
  obsolete field (§8).
- The button was the last link of the Session tab's toggle chain, so the
  chain closes up without a change to its anchoring.

### Follow-up — a stale carrier after an upgrade

**Status: done.** Found on the first real install: the tracker was redeployed
and its `/feed.lua` still answered the version 3 carrier the previous tracker
had published, which was copied over a slot and read as an empty one.

- The feed routes refuse a file that is not of the current feed version
  (§6.5).
- The addon names a version 3 feed left in a slot (§7.4, §7.11).

### Follow-up — the attached frame never appeared

**Status: done.** Every §9 gate is green through `addon/scripts/ci_local.sh`
(857 tests). The owner then saw the frame in game on Forever, after copying
the addon over an install that still held the old code: shown, visible,
owned by `GameTooltip`, nine rows, 472 by 147 pixels, no error reported.
The rest of §10 steps 2 to 6 (Shift, a chat link, an auction-house row, the
flip at the screen edge, combat) is the owner's and was not reported.

Found on the first real hover: the hook fired (the processor path), the
render ran without an error and the frame was recorded as shown, yet
`IsShown()` answered false right after `Show()` and nothing was visible,
Shift or not. Three things in the lifecycle differed from how the default UI,
OribosExchange's LibExtraTip and TSM show a tooltip of their own (Appendix C);
all three are now theirs:

- The owner was set once, at creation. Every reference sets it on every
  show: `TooltipComparisonManager:Initialize` for the default UI's comparison
  tooltips, `GameTooltip_ShowSimpleTooltip` and its siblings,
  LibExtraTip's `Attach`, TSM's `ExtraTooltip:Attach`. The frame now sets its
  owner on every show, before the lines (§7.4).
- The display was scheduled for the next frame (`C_Timer.After(0)`). The
  client calls the post-calls before it shows the owner
  (`TooltipDataHandlerMixin:InternalProcessInfo`) and re-processes a shown
  tooltip every 0.2 s (`GameTooltip_OnUpdate`), so a deferred frame is down
  from each clear until the next frame comes. It is now shown inside the hook
  and placed again when the owner is shown or resized (§7.5.2, §7.5.3).
  `C_Timer` left the compat manifest with it.
- Item data processed on another tooltip took the frame down. The client's
  comparison tooltips go through the same processor; LibExtraTip and TSM
  ignore a tooltip that is not theirs. So does the addon now (§7.5.2).

Kept against the two libraries: the owner's `Show` is not called. Both call
it to get the final layout first; the client's own code
(`GameTooltipDataMixin:SetWorldCursor`) warns that a tooltip shown by addon
code taints what it reads back from it. The frame is placed again through the
owner's own hooks instead.

### Follow-up — `Last listed` and coin icons

**Status: implemented; not yet seen in game.** A line-by-line comparison with
OribosExchange's tooltip (Appendix C) found one signal this tooltip lacked and
one display option worth having. The owner chose to keep the attached frame as
it is: OribosExchange writes its lines into the game's own tooltip, and that
difference stays.

- OribosExchange says how many days ago an item was last *seen*; the tooltip
  only said when it last *sold*. The record gains `daysSinceListed` in its
  `live` group (§5.5): 0 for anything the newest snapshot lists or the fold saw
  today, else the age of the hour fold's newest day for it. It rides the
  ranking's hourly low context (`LowContext::last_day`, off the same
  `daily_lows` read), so no query was added (§6.3). The tooltip gains the
  `Last listed` line (§7.6) with the key `listed` (§7.7), the panel its
  checkbox, `GetMarketInfo` its field. The golden record `items[194784]` is
  the one that carries the date alone; its d1 block went with it, since a
  listing today and a date three days old cannot both be true.
- The layout change is additive inside v4: bit `0x08` of `live.lflags`, the
  field written last. An older addon refuses such a record (a flag bit with no
  meaning) and drops it, so the tracker and the addon move together: deploy the
  tracker, then `addon-sync` or a copy of the new addon, never the reverse.
  The addon is bumped to 0.1.1 (TOC and `A.VERSION`), so an install of this
  code is told apart from the 0.1.0 one that drops those records.
- Prices can read as the client's own coin icons: the `coins` setting (§7.7),
  `/amdb coins on|off`, a panel checkbox. The core never calls
  `GetMoneyString`: `Format.setCoinIcons` takes a renderer the options adapter
  installs (`syncCoins`, at the login and after each change), and a renderer
  that raises or answers no string is passed over for that call. Without the
  API the setting stays off and the command says why. `GetMoneyString` joins
  the compat manifest as an optional global.
- What OribosExchange has and this addon leaves out, by the owner's choice: a
  region-wide median and a "sold by vendors" flag (§13).
- Every §9 gate is green: `addon/scripts/ci_local.sh` (884 tests) and the
  tracker's fmt, clippy and tests.

### Follow-up — Live p05

**Status: implemented; not yet seen in game.** The owner asked for the latest
p05 — the 5th percentile of what is listed right now — in the default panel.
Until now a percentile showed only in the Shift detail, per span, and nothing
live beyond the floor.

- The store computes `p05` as it records a snapshot, with the metrics engine's
  own estimator (one sample per listing, nearest rank), and keeps it in
  `snapshot_item_floor.p05` (§6.3): a shape-guarded additive ALTER after the
  migration ladder, a partial index over the rows not yet healed, and a
  one-time rebuild of a snapshot's floor rows on first read when they predate
  the column. No schema version bump.
- The record's `live` group carries it as bit `0x10` of `live.lflags`, written
  after `qtySum` (§5.5); an orphan is refused like `qtySum`'s. The tooltip
  shows it as `Live p05`, right under `Min buyout`, with the key `p05` (§7.6,
  §7.7); `GetMarketInfo` answers `p05Now`. The addon is bumped to 0.1.2: the
  0.1.1 addon drops a record that carries the bit, so again the addon moves
  before or with the tracker.
- The golden fixture covers every shape: `p05` with and without `qtySum`, a
  listing without `p05`, and nothing listed.
- Every §9 gate is green: `addon/scripts/ci_local.sh` (893 tests) and the
  tracker's fmt, clippy and tests.

### Batch 9 — tracker: the `names` and `recipes` sections (§5.12, §5.13)

**Status: implemented; not yet seen in game.**

1. `NameEntry` and the two snapshot fields (§6.1); `names_for` on
   `ItemCatalogRepository`, the SQLite implementation (one query), the fakes.
   Landed as: `ItemCatalogRepository::names_for(flavor, ids)` with a default
   that loops `by_id` (the fakes need nothing), and the SQLite override in
   500-id chunks like `sell_prices`.
2. `FeedCodec::carrier` renders both blocks after the records with their
   guard lines; `json_twin` the two keys; the refusals (§6.2). The golden
   fixtures regenerated with the new entries (§5.11).
3. `DatabaseExportService` step 9; `ExportOptions.reagents` from
   `[export].reagents` (§6.3), passed through by the scheduler and the CLI.
   The crafting report is read once per build and feeds both the records'
   craft group and the `recipes` section.
4. Tests (§10): the renderer's section tests, the golden trio's section
   check, the export's section test, the store's `names_for` across a chunk
   boundary, the config switch. README (§6.9).

- Every §9 gate is green: the tracker's fmt, clippy and 526 tests, and
  `addon/scripts/ci_local.sh` (893 tests) over the regenerated golden carrier.
- The current addon (0.1.2) loads a carrier with the sections unchanged: it
  reads the three record tables and nothing else, and the guard lines create
  tables it never looks at — checked by `market_files_spec` running the new
  golden carrier through the real store.

### Batch 10 — addon: the reagents subsystem (§7.12)

**Status: implemented; not yet seen in game.**

1. `Core/market.lua`: the builder's two tables, their validation and the
   market's `names` / `recipes` fields (§5.9); specs.
2. `Core/reagents/` — `rows`, `feed_names`, `book_source`, `tooltip_source`,
   `service` — each with its spec (§10).
3. `Adapters/reagents_game.lua` with its spec; the compat manifest,
   `.luacheckrc` and `.luarc.json` in the same change (§9): `C_Item`,
   `C_TooltipInfo`, `C_Timer` and `USE_COLON` as optional globals,
   `GET_ITEM_INFO_RECEIVED` as an optional event.
4. `Core/tooltip_lines.lua` appends `context.extraRows` before the detail
   footer; `Adapters/tooltip.lua` takes an optional contributor and keeps
   its answer (§7.5.2); specs. The adapter also reads the owner's lines
   through `C_TooltipInfo.GetHyperlink` on the script path.
5. `Core/settings.lua` (`reagents` line key, `reagentsTooltip`),
   `Core/panel_rows.lua`, `Adapters/options.lua` (`/amdb reagents …`, the
   client index handed over as `reagentsIndex` for its state line); specs.
6. The TOC block and the adapter line; `addon_bundle.rs`; the addon bumped to
   0.1.3; this file's §7.1 and the manifest version of §7.9.

- What the implementation settled beyond the spec text: a name is kept only
  with the id it resolved to (`craftedName` is nil when `crafted` is); the
  summary says `0 of N reagents` when nothing is priced; the game index's
  warm-up retries the ids the client did not hold once more, then stops; the
  event frame is created with the timer, never without one.
- A bootstrap spec loads the addon without the subsystem's six files and
  pins the removal claim: the tooltip builds without a contributor and
  nothing is said.
- Every §9 gate is green: `addon/scripts/ci_local.sh` (965 tests) and the
  tracker's fmt, clippy and 526 tests, the bundle drift test included.

### Batch 11 — docs and in-game validation

**Status: docs done; the in-game pass (§10, step 9) begun — the block seen
on a recipe item; two findings fixed and the parser anchored on the layout
the owner pointed out; the rest is the owner's.**

1. README: the carrier sample, the configuration row and the authoring
   snippet (§6.9) landed with batch 9; the feed bullet of "What it does"
   names the two sections too. The addon README gained the `Reagents` line in
   its standard sample and its line table, a `Reagents` section (the two
   sources, the p05 cost against the `Crafting` cost, the Shift block, the
   two switches and the two caveats of §13), the `reagents` command forms,
   the `Parse recipe tooltips` box, the malformed-sections chat line and the
   subsystem's removal note for developers.
2. In game, step 9 of §10: not yet run. Findings go back into §10, §12 and
   §13.

Writing the README against the code found one drift. §7.6 and §7.12.7 put
the standard `Reagents` line after `Crafting`, and the options panel lists
it right after `Crafting` too; batch 10 had appended it after the
other-market lines, following §7.3's looser wording. The code now follows
the design — after `Crafting`, before `Deal` and the other markets, where
the craft line stands when the record has none — and §7.3, §10 and the two
specs say so. Nothing moved under Shift.

- Every §9 gate is green: `addon/scripts/ci_local.sh` (966 tests) and the
  tracker's bundle drift tests. The tracker's code is untouched by this
  batch.

**First in-game finding (step 9, Forever, addon 0.1.3, a slot fed by the
previous tracker).** Hovering `Plans: Sageblade` (22383) with Shift showed
the detail block and no reagent rows; `/amdb reagents` answered `0 names · 0
recipes · client item index 0`. Two causes, one of them a bug:

- The feed in the slot predates the sections, so the book had nothing and
  every reagent name fell to the client index — which is what it is for.
- The index never warmed: the adapter read `C_Item.GetItemInfoByID` and
  expected a table with `name`. The Forever client documents
  `C_Item.GetItemInfo` and `GetItemInfoInstant` alone (`ItemDocumentation.lua`
  of build 1.60.1.70790; its own FrameXML calls `C_Item.GetItemInfo(itemID)`
  and takes the name as the first of positional returns, nothing for an item
  it does not hold). So `itemReader()` answered nil, `Index:start()` returned
  before the ticker, and the index stayed empty for the session. The reader
  now uses `C_Item.GetItemInfo` and the positional name (§7.12.6); a ticker
  handed out as an object is kept rather than replaced by the `After` chain.
  The spec's fake takes the documented shape, with no `GetItemInfoByID`, so
  the suite would have failed on the old reader. §9 gains the rule: a game
  API's name and shape are read from the generated documentation and the
  client's own call sites, never from memory.

**Second in-game finding (same session, the fixed adapter in the folder, the
slot still without sections).** `Recipe: Swiftness Potion` (2450) with Shift:
the detail block, no reagent rows, again. The crafted potion carries a
`Use:` line of its own above the recipe's (Appendix A), and the parser took
the **first** `Use:` line as the trigger — the recipe's reagent line was read
as `Requires Level 5`, which resolves nothing, so the source answered nil
before any name was asked for. The Runecloth fixture had no `Use:` on its
output, so the specs could not see it. Every `Use:` line is now tried in
order and the first whose next line resolves is the recipe's (§7.12.4) —
structural still, nothing keyed on the English trigger. The potion tooltip
is the second fixture of Appendix A and of the parser's spec.

**Then the block showed, and the owner asked** whether the reagent line is
not always the line above a `Requires … (N)` line. It is, in every recipe
tooltip seen (Appendix A). The trigger is now anchored on that layout first —
`Use:`, reagent line, a line ending in `(N)` — so the reagents show by name
on a feed without `names` before the client index warms, and resolution is
the fallback for a layout that differs (§7.12.4).

Still to see in game, after the tracker is redeployed and the markets
resynced: the block on a feed with the sections (the book on the output, the
parser on the recipe item), the unpriced case, and the client index filling on
a sectionless feed (`/amdb reagents` growing past 0 within a second of the
first hover; a whole market takes about a minute at 40 ids a tick, items
before commodities, so a recipe whose reagents are commodities may wait
most of it).

### Follow-up — the reagent profit

**Status: implemented; not yet seen in game.** Asked for once the block
showed: the profit as an amount and as a percent, at both levels.

- The profit is `makes × reference − Σ qty × p05`, the output's value times
  what one make yields less the p05 cost; the percent is the return on the
  cost, as the tracker's `/crafts` counts its ROI. It shows only over a
  fully priced recipe with a known output — never over part of a cost — and
  the percent only over a cost above zero. Losses in bad, gains plain: the
  `Crafting` line's manner, whose `cost -> profit` shape the standard line now
  shares (§7.12.7).
- It is before the auction house's cut, which the addon cannot know; the
  `Crafting` line's profit is after it. Said in the README and in §12.
- `makes` scales the output, and says so: `output 20g ×5`, `Crafts … ×5`.
  The tooltip source answers one per make (§13); the book's entries carry it.
- Every §9 gate is green: `addon/scripts/ci_local.sh` and the tracker's
  bundle drift tests.

### Follow-up — Ctrl hides the frame

**Status: implemented; not yet seen in game.** Asked for beside the Shift
block: a key that hides the panel altogether while it is held.

- Ctrl takes the attached frame down and keeps what it rendered; the release
  builds it again at the detail level the keys say then, from the set the
  hook answered — its lines are not re-read (§7.5.2 step 7). While held,
  every build keeps the frame down, so the client's 0.2 s re-process alone
  brings it back on the processor path, and a hover under Ctrl shows nothing.
- The key's state is read, not the event's direction. `IsControlKeyDown` and
  the event's `LCTRL` / `RCTRL` key names were read from the build's generated
  documentation (`InputDocumentation.lua`: the `IsShiftKeyDown` shape) and
  the client's own call site (`Blizzard_Kiosk`), not from memory (§9). The
  global joins the compat manifest with its fallback.
- No setting: the frame is only ever deferred, never changed. The owner's
  clear and hide and the master switch forget the kept display, so a release
  raises nothing the game has taken down.
- Every §9 gate is green: `addon/scripts/ci_local.sh` (990 tests).

### Batch 12 — the column: the primary and the sections

**Status: implemented; not yet seen in game.** The tooltip's frames split, so
that a contributor's block is a frame of its own and a second contributor
can have another without the primary growing: the owner's plan, with the
choices made planning it — a section is its own box at the standard level
too, the contributors' registration order is their priority, and a stack
that fits nowhere leaves its farthest frame out. A standalone section, for
an item the market has no record of, is the next batch.

- `Adapters/tip_column.lua` shows, places and hides the frames as one: the
  primary beside the owner as the one frame was, a section frame per
  contributor part under it, above it when the screen's bottom is near, the
  farthest down when neither side has room (`Anchor.fit`, §7.5.3). The frames
  are named — the client's own idiom; the dump of 1.60.1.70790 creates no
  unnamed `GameTooltip` to verify the other way — the primary clamped, a
  section not.
- `Core/tooltip_lines.lua` lost its `extraRows` seam: the builder is the
  market rows again. The adapter builds a section part instead, never for a
  collapsed owner — the builder had swallowed the rows there; the adapter
  had to learn it.
- Visible: the `Reagents` line stands in a box of its own under the panel at
  the standard level; under Shift the block is that box. Nothing else moved.
- The height a section reads right after `Show()` is the one number the fit
  depends on that no spec can vouch for. The anchors are live, so a wrong
  first read only miscounts what fits, and the owner's `OnShow` follows the
  hook at once, where the fit is taken again with the laid-out frames. The
  screen's edges are the owner's to see (§10, step 6).
- A `nil` height ended the array early in the first cut — `#{ nil }` is 0 —
  and the fit, seeing no sections, took the section down; the column now
  sends `false` for a height it cannot read, and the spec pins it.
- Every §9 gate is green: `addon/scripts/ci_local.sh` (1011 tests) and the
  tracker's bundle tests, whose embedded table carries the new file. Addon
  0.1.4.

### Batch 13 — a section alone

**Status: implemented; not yet seen in game.** The second step of the column:
the contributor is asked before the record is consulted, and an item the
primary market has no record of gets its section alone — a bind-on-pickup
recipe, an item the auction house never listed — where before it got
nothing, reagents included (the §13 limitation this closes).

- The lone section wears the primary's header (`TooltipLines.header`, now
  published): the title, the market and its age, so the frame says whose it
  is and where the prices come from. It renders into the primary frame; no
  section frame, no lead-less stack. Shift rebuilds it from the kept set,
  Ctrl takes it down and back, a collapsed owner gets nothing — as for any
  column.
- The context is built without a record: `category` nil, no other markets
  (no primary reference to compare against); the reagent rows read the level,
  the collapse and the settings, none of which needs a record.
- Broader than personal items, and said so: any hovered item without a
  record that the parser matches — a chat link to a never-listed recipe —
  gets the frame. The parser answers nothing without a trigger and a
  resolving reagent line, so the cost is one string scan per such hover.
- Every §9 gate is green: `addon/scripts/ci_local.sh` (1017 tests).

### Batch 14 — the crates, the second contributor

**Status: implemented; not yet seen in game.** The second contributor, on the
plan the owner chose: each bundle at `qty × p05`, the cheapest over the
priced ones, no profit (the filled crate binds), its own box at the standard
level, registered after the reagents (§7.13).

- `Core/crates/` — `source`, `rows`, `service` — each with its spec, and
  `tooltip_crates_spec` for the adapter's side with both real services: the
  port's second implementation, which is what proves a seam generic.
- The name resolver became a shared port in earnest:
  `Core/reagents/feed_names.lua` moved to `Core/feed_names.lua` with the
  `AmdbNameResolver` declaration and `FeedNames.chain` (the reagents'
  `Service.chain` delegates), and `Adapters/reagents_game.lua` became
  `Adapters/item_index.lua` (`A.ItemIndex`), since it was never the reagents'
  alone. The specs were renamed with them.
- The adapter's seam widened from one contributor to a list in order of
  priority (`contributors`, `pending.sets`), with the column's cap enforced:
  a third section is left out from the last and reported once. The type the
  adapter sees is `AmdbTipContributor`; the reagents' own port name stays in
  §7.12.2 as its implementation of it.
- The parser's first cut demanded the digits right after the dash; the
  tooltip writes `- 40 Runecloth`, a space between. The fixtures are the
  owner's captures (Appendix A), and they caught it at once.
- Line key `crates`; the panel's checkbox count, the `/amdb lines` output and
  the panel's height follow it (the specs pin the new numbers: eleven lines,
  594 px).
- Every §9 gate is green: `addon/scripts/ci_local.sh` (1047 tests) and the
  tracker's bundle tests, whose embedded table carries the moves and the new
  files.

### Follow-up — the section's header font, and the arrow

**Status: implemented; the font fix not yet seen in game.** The column's
first in-game sight (batch 12, a recipe's one-line section under the panel):
the line read larger than the panel's, and the arrow between cost and profit
was a box.

- The font: `GameTooltipTemplate` gives a tooltip's first line the header
  font — `SharedTooltip_OnLoad` sets `TextLeft1` by the frame's `textLeft1Font`,
  which the base template leaves at the header and the client's
  `SharedNoHeaderTooltipTemplate` overrides to `GameTooltipText` with two
  KeyValues (`Blizzard_SharedXML/SharedTooltipTemplates.xml`,
  `SharedTooltipTemplates.lua`, build 1.60.1.70790). The primary's first line
  is its title, so the font suits it; a section's one line is data. Sections
  are now created untitled: the two names set on the frame and the font
  objects set on `TextLeft1` / `TextRight1`, each under pcall. Not the
  unification — one frame or two, the first line would have been the header
  font; two rows were not the answer.
- The arrow: `→` is not in the Forever tooltip's font. The `Crafting` line and
  the reagent summary now write `->`, the house rule of §12 being text signs
  all along.
- Every §9 gate is green: `addon/scripts/ci_local.sh` (1049 tests).

## 12. Risks and mitigations

| Risk | Mitigation |
|---|---|
| No interface dump of these clients exists, so game APIs are unverified. | The default UI's own code of build 1.60.1.70790 is at hand and matches every line number a frame dump of the Forever client names (Appendix C): a game idiom is checked against it first. Otherwise nil-guard every surface; both tooltip hook paths; the compat manifest records each fallback; in-game checklist in §10. |
| Retail path cannot be tested here. | Code paths are flavor-agnostic; retail is documented as untested until the owner runs step 9. |
| Packing bugs would corrupt every number. | Integers only, a printable-only alphabet, a Rust reference decoder, and the golden trio pinned from both languages. |
| Data goes stale between syncs. | Age is always visible; stale markets are flagged; the sniper's valuation refuses stale evidence (§8). |
| A market file copied into a git checkout over a tracked slot shows as modified. | Same as today's `feed.lua`; `git checkout` restores the placeholder. Documented in the README. |
| The attached column mis-anchors under UI scale. | Side decision is a pure function over effective-scale-corrected numbers; the primary is clamped to screen; checked in step 6 of §10. |
| A section's height read before the client lays its frame out miscounts what fits the screen. | The stack's anchors are live, so the frames stand right whatever the count; the fit is taken again at every `place`, and the owner's `OnShow` follows the hook at once; checked at the screen's edges in step 6 of §10. |
| Addon code on the Settings window's open or close path can get Log Out and Exit blocked (Mastercraft's finding on Forever). | The canvas frame has no `OnShow`, `OnHide`, `OnRefresh`, `OnCommit` or `OnDefault`; it refreshes on its own `OnUpdate` (§7.8). Checked in step 7 of §10. |
| A new addon file is never added to the embedded table. | The drift test walks the folder and fails in both directions until it is, and `include_str!` rebuilds the server whenever an embedded file changes (§6.7). |
| A bad download replaces a working addon file or market. | The tracker verifies each addon download against its manifest hash, and the service verifies each carrier before it replaces a slot; a failure leaves the file as it was (§6.7). |
| Export reads a scan that lags the newest snapshot. | Live group is read from the snapshot directly; scheduler refreshes scans before publishing. |
| A redeploy keeps the feed volume, so an older tracker's carrier stays on disk until the first cycle. | The feed routes answer 404 for a file that is not of the current feed version (§6.5), and the addon reports a version 3 feed left in a slot (§7.11). |
| Tooltip font lacks special glyphs on Forever. | Signs are `+` / `-` / `->` text — the `→` the reagent summary first used rendered as a box, in the first in-game sight of it (§11) — and the sparkline is textures. |
| A tooltip idiom of our own, where the default UI's is different, fails with no error in game: the attached frame stayed down through a whole session (§11). | The lifecycle follows the default UI's comparison tooltips, LibExtraTip and TSM (§7.5.2), and the first hover in game is run before a tooltip change is called done. |
| The recipe tooltip's text is one client's: another flavor, locale or server may lay its lines out differently, and retail's carries no reagent line at all. | The parser keys on structure (a `Use:` line followed by a line whose pieces resolve, the first line after the blank for the crafted item), answers nothing when none resolve; it has its own switch; the recipe-book source is exact and independent; another mechanism is one port implementation (§7.12). |
| The crate tooltip's text is one client's: a locale may spell the dash or the `Use:` label its own way, another list may follow a `Use:` line, or the rows may be laid out differently. | The parser reads both layouts seen (rows inside the `Use:` line, rows as lines after it), keys on `- <qty> <name>` alone, stops at the first other row and answers nothing without a bundle; it has its own line key; the captures of Appendix A are its fixtures (§7.13.4). |
| A crafted item carries a `Use:` line of its own above the recipe's (a potion's effect): the first `Use:` taken, the reagent line read as the requirement under it. | The trigger is found by the layout first — `Use:`, reagent line, `Requires <profession> (<skill>)` — and by resolution only when no line reads as that requirement (§7.12.4); the potion of Appendix A is a fixture. |
| The layout is one client's: a flavor or locale without the skill line, or a trigger two lines above a line ending in `(N)`. | Resolution is the fallback; a false anchor would show reagent names unpriced, which the Shift block makes visible at once; the parser has its own switch. |
| `Σ qty × p05` reads like a cost but assumes every unit fills at the 5th percentile. | The sum is labelled `p05 cost`; the crafting cost stays the tracker's own `Crafting` line (decision 12). |
| Two profits on one tooltip read against each other: the `Crafting` line's is after the auction house's cut and at 7-day values, the reagent profit before the cut and at p05. | The reagent profit stands next to its `p05 cost`, so its basis is named; the cut is not the addon's to know, and the README says so (§7.12.7). |
| The `names` section grows every market by about 190 KB, loaded at every login. | One string per record, indexed once per market on first use; `[export].reagents = false` drops both sections. |
| The in-game index can request thousands of items. | Throttled batches in the background, once per market per session, and only after the feed's names missed. |
| The reagent block makes the column tall. | The standard level keeps one line, in a box of its own under the primary; the block is Shift-only and behind the `reagents` line key; a stack that fits nowhere leaves its farthest frame out (§7.5.3). |
| A slot's feed predates the two sections (a tracker not yet redeployed): the book answers nothing and every recipe name falls to the client index. | The index is the designed fallback, and `/amdb reagents` says `0 names · 0 recipes` so the cause reads at once; redeploy the tracker and resync (§11, batch 11). |

## 13. Known limitations and later work

- The sparkline is a gap-blind series of the observed days, oldest first: the
  daily lows carry no day stamps, so a day without a listing leaves no gap.
  Day-stamped lows need a new bulk read.
- The value, evidence and position groups need a scan row — a listing inside
  the ranking's 7-day window. An identity last seen 8–30 days ago exports its
  span blocks, the date of its last listing and nothing else.
- `vendorPrice` reaches a record only while the item is listed in the newest
  snapshot: the ranking's scan loads the vendor prices of the listed items
  alone, and the export adds no catalog read of its own.
- No "best time to buy" line: the buy-timing service is per item only; a
  whole-market export needs a pre-aggregate.
- Pets are per species; a multi-variant species exports spans only. The
  tracker holds variant-exact data and OribosExchange derives the breed from
  the link, so exact pets can be added later. Battle-pet tooltips
  (`BattlePetTooltip`, `FloatingBattlePetTooltip`) are not attached to either;
  OribosExchange hooks both.
- No region-wide median and no "sold by vendors" flag, both of which
  OribosExchange's tooltip carries. The first needs data beyond the tracked
  targets (a median of three realms is not a region); the second needs a
  vendor catalogue, which the API does not expose (`vendorPrice` is what a
  vendor pays, not what one charges). Declined by the owner on 2026-11-27.
- Gear variants (item level, suffix) are not separated: the tracker is
  item-id grain.
- No in-game inspector window, deals browser or live auction-house refresh.
- Each market is a slot file. Per-market load-on-demand addons would avoid
  overwriting tracked placeholders.
- Automatic house detection is not attempted: OribosExchange's table
  disagrees with the owner's API-verified house ids (the README's example
  uses the verified ones).
- Retail is compatible by construction but untested in game.
- The panel goes to the right of the game's tooltip unless that would cross
  the screen's edge. The client puts item comparison tooltips beside the same
  tooltip by its own rule (`TooltipComparisonManager:AnchorShoppingTooltips`:
  the side its owner is not on, when they fit there; else the side with more
  room), so with comparisons on the two can overlap. Read from the two
  anchoring rules; not yet seen in game.
- `addon-sync` places every target the tracker reports: `--market` pins a
  market to a slot but cannot leave one out, and a slot no run claims is
  never reset to its placeholder (delete the file, or copy one from the
  release zip).
- The addon routes send no validator (no ETag), and every sync downloads
  each addon file and carrier in full: about 300 KB for the whole addon and
  up to a few MB per market.
- Reagents from the recipe tooltip (§7.12) are read from the Forever
  client's text: retail's recipe tooltip carries no reagent line, so there
  only the recipe-book source answers. `makes` is not in the text and reads
  as 1; a name shared by several items resolves to the lowest id; a client in
  another locale than the catalog's resolves nothing from names. The sum is
  a p05 floor, not a crafting cost.
- A recipe read from a tooltip is valued at one unit per make — the text does
  not say how many it yields — so its profit understates a multiple-output
  recipe; the book's entries know `makes` and scale.
- The recipe-tooltip parser is wired to the processor path's payload; on the
  script path it reads the lines through `C_TooltipInfo.GetHyperlink`, and
  without that namespace it sees no lines there.
- This flavor's profession window lists learned recipes only
  (`Blizzard_ProfessionsTemplates/Camelot/Blizzard_Professions.lua` forces
  "show unlearned" off after every list), so the authoring snippet covers the
  recipes a character knows; the rest of the book is written from Wowhead.
  Whether `GetRecipeSchematic` answers for an unlearned id was not tested.

## Appendix A — research evidence

Measured on the live `forever-eu-pvp-alliance` feed on 2026-11-25 under
Lua 5.1.5 (x86-64), a proxy for the client's VM:

| Quantity | Verbose v3 (today) | Packed (prototype of v4) |
|---|---|---|
| File size | 8.59 MB | 1.41 MB (17 %) |
| Entries | 7,564 (6,106 item, 1,458 commodity, 0 pet) | same |
| Bytes per entry | about 1,140 | 136 raw, 182 as text |
| Load / compile time | 61 ms compile, plus table construction | 14 ms |
| Memory as Lua tables | 41.9 MB (feed), 44–47 MB retained by the store, 83.6 MB peak | 1.8 MB retained |
| Round-trip | — | lossless on all 7,564 records, 30,081 spans |

Other facts:

- 98 % of entries carry all four spans; no item id is exported in more than
  one category today.
- OribosExchange's Forever EU data file is 3.6 MB for about 55,000 items.
- The sniper's ingest is category-blind (it ignores `category` and replaces
  per key), which is latent today because no id is dual-category.
- All pinned Lua tools are present on the development machine: WSL has
  Lua 5.1.5, luacheck 1.2.0 and busted 2.2.0; the sniper repository's
  gitignored `tools/` has StyLua 2.6.0 and lua-language-server 3.19.1.

Checked in game on 2026-11-29 on the Forever client (interface 16001):

- The tooltip of a recipe item (`item:14504`, Pattern: Runecloth Shoulders)
  carries the output's own block (lines 3–10), `Use: Teaches you how to sew
  Runecloth Shoulders.` (11), the reagent line `Bolt of Runecloth (7),
  Ironweb Spider Silk (2), Rugged Leather (4), Rune Thread` (12 — no prefix;
  a bare name is one unit) and `Requires Tailoring (260)` (13). A line has
  `leftText`, `leftColor`, `type`, `wrapText` and nothing else; the payload
  carries `id` and `hyperlink` for the recipe item alone. Names, never ids:
  hence the `names` section (§5.12).
- The same client's tooltip of a potion recipe (`Recipe: Swiftness Potion`,
  item 2450), seen in game on 2026-11-29: `Recipe: Swiftness Potion` (1), a
  blank (2), the crafted item's block from `Swiftness Potion` (3) — and the
  crafted potion carries a `Use:` of its own, `Use: Increases run speed by
  50% for 15 sec.` (4) over `Requires Level 5` (5) — then the recipe's
  `Use: Teaches you how to make a Swiftness Potion.` (6), the reagent line
  `Swiftthistle, Briarthorn, Empty Vial` (7 — all bare names) and
  `Requires Alchemy (60)` (8). Two `Use:` lines: the first belongs to the
  output, and the parser that took it read `Requires Level 5` as the reagent
  line and answered nothing (§7.12.4, §11 batch 11).
- The invariant the owner spotted, after the fix showed the block: the reagent
  line is always the line **above** a requirement. Four recipe tooltips seen
  in game on the Forever client — Runecloth Shoulders (14504), Sageblade
  (22383), Swiftness Potion (2450) and Dark Iron Plate (132743, `Dark Iron
  Bar (20), Heart of Fire (8)` over `Requires Blacksmithing (260)`) — all end
  the recipe's part as `Use: Teaches you how to …`, the reagent line,
  `Requires <profession> (<skill>)`. So the trigger is anchored on the layout
  (a line ending in `(N)` two lines under a `Use:`), and resolution — which
  needs names — is only the fallback (§7.12.4).
- Waylaid Crates, captured in game on 2026-12-25 on the Forever client by
  printing every line's left and right text: `Waylaid Crate: Artisan
  Textiles` (248698) and `Waylaid Crate: Expert Ingots` (248709) both put the
  whole list in the `Use:` line's own text — `Use: Fill the crate with any
  bundle from the following list:`, then `- 40 Runecloth`, `- 20 Thick
  Leather` (the first), `- 20 Mithril Bar`, `- 15 Steel Bar`, `- 10 Gold Bar `
  (the second), each after a newline, a space after the dash, a trailing
  space on some rows — with an empty right column, and `Requires Level 35` /
  `Requires Level 20` as the next line. Screenshots of `Waylaid Crate:
  Expert Parts` (248710: 8 Iron Strut, 5 Iron Clasp, 2 Unstable Trigger,
  5 Mithril Casing) and `Expert Curiosities` (248694: 4 Greater Mystic
  Essence, 6 Small Radiant Shard, 2 Large Radiant Shard) show the same shape
  with two to four bundles; one row is one bundle. The owner's reading of
  the rule: anything between the `Use:` line and `Requires` (§7.13.4).
- `C_Item.GetItemInfo(itemID)` is the item reader of both flavors: the
  generated API documentation of build 1.60.1.70790
  (`Blizzard_APIDocumentationGenerated/ItemDocumentation.lua`) lists
  `GetItemInfo` and `GetItemInfoInstant` under `C_Item` and no
  `GetItemInfoByID`; the document gives `GetItemInfo` positional returns
  (`itemName`, `itemLink`, `itemQuality`, …, `MayReturnNothing`), and the
  client's own FrameXML calls it with an item id and takes the name first
  (`local name, link = C_Item.GetItemInfo(itemID)`). `GET_ITEM_INFO_RECEIVED`
  carries `itemID` and `success`. `C_Timer.NewTicker` returns a
  `TickerCallback` object.
- `C_Item.GetItemSpell` for that item answers `Learning`, 402265 — a generic
  learn-spell shared by recipe items, so no item → recipe-spell path exists
  client-side, and `GetRecipeSchematic` needs a spell id the tooltip never
  carries.
- `C_TradeSkillUI.GetFilteredRecipeIDs()` answers 119 ids with the tailoring
  window open; `GetRecipeSchematic(18401)` answers `Bolt of Runecloth`,
  output 14048, makes 1, one `Basic` required slot of 5 × 14047 — exact ids
  and quantities where the spell id is known. For an id outside the list it
  answers an empty schematic (no name, no output, 0–0, no slots), not an
  error.

## Appendix B — extraction inventory

What moves out of the sniper repository (`Riketta/AuctiMogger` @ `83da07c`):

| Piece | Where it was | Disposition |
|---|---|---|
| Data carrier | `AuctiMoggerTracker/` (toc + placeholder `feed.lua`) | Replaced by the slot files. |
| Ingest | `domain/rest_ingestor.lua`, `adapters/inbound/tracker_feed.lua` | Replaced by `Core/record.lua` and `Adapters/market_files.lua`. |
| Store | `market` map in `adapters/outbound/history_db.lua` | Replaced by `Core/market.lua`; no SavedVariables. |
| Tooltip | `ui/item_tooltip.lua` | Replaced by `Adapters/tooltip.lua` + `Adapters/extra_tip.lua`. |
| Contract docs | SPEC.md sections `AuctiMoggerTrackerFeed`, `AuctiMoggerDB.market`, "Item tooltips" | Pointers to this file. |
| Specs | `rest_ingestor_spec.lua`, `tracker_feed_spec.lua`, `item_tooltip_spec.lua`, market parts of `history_db_spec.lua` | Deleted; replaced by the specs in §10. |
| Tooling | `check_toc.lua`, `check_compat.lua`, `run_tests.lua`, `assert_lls_clean.lua`, `ci_local.sh`, `bootstrap-tools.sh` | Copied and scoped to `addon/`. |
| Kept in the sniper | `domain/metrics.lua` and `spec/metrics_parity_spec.lua` | The live-tail statistics and their golden vectors stay. |

## Appendix C — references

- **OribosExchange** (v1.4.20261124) — the model for data delivery: binary
  price records inside Lua strings, decoded per hover; public
  `OEMarketInfo(item, table)` and Tekkub's `GetAuctionBuyout`; per-character
  line toggles. Its tooltip lines (`buildExtraTip`, `OribosExchange.lua`
  384–419: breed and species of a pet, data age once past three days, the
  realm's four-day median, the region median, days since last seen — or
  "sold by vendors" — all toggleable) go **into the game's own tooltip**
  through `LibExtraTip:AddLine` with `embed = true`; it shows no frame of its
  own. The attached panel here follows TSM and LibExtraTip's extra tip (next
  entry), not OribosExchange. Its `coins` toggle (`GetMoneyString`) is the
  model of §7.7's `coins`; its `days since last seen` of §5.6's
  `daysSinceListed`.
- **TradeSkillMaster** — the line catalogue users expect: Min Buyout, Market
  Value with trend, Sale Rate, Avg Daily Sold, Crafting Cost with profit,
  Sold min/avg/max, Expired since last sale; every line toggleable.
- **Mastercraft** (Forever, interface 16001) — tooltip sections with switches.
- **AuctiMogger** (sniper) — house Lua conventions, the compat manifest, the
  re-entrancy lesson behind the busy guard.
- **Blizzard interface code 1.60.1.70790** (`BlizzardInterfaceCode`) — the
  tooltip lifecycle the addon follows: `Blizzard_SharedXMLGame/Tooltip/
  TooltipDataHandler.lua` (`InternalProcessInfo`: lines, post-calls, then
  `Show`), `Blizzard_SharedXML/SharedTooltipTemplates.lua`
  (`GameTooltip_ShowSimpleTooltip` and its siblings set the owner before
  every show), `Blizzard_GameTooltip` (`GameTooltip_OnUpdate`, the 0.2 s
  refresh) and `TooltipComparisonManager.lua` (a second tooltip set up
  beside the item tooltip on every comparison). Every line number a frame
  dump of the Forever client names matches it.
- **LibExtraTip** (OribosExchange, `libs/LibExtraTip`) and TSM
  (`LibTSMWoW/Source/UI/ExtraTooltip.lua`, `Service/TooltipWrapper.lua`) —
  two attached-tooltip implementations: the owner set on every attach, shown
  inside the post-call, released on `OnTooltipCleared`, a tooltip that is
  not theirs ignored.
- **Blizzard interface code 1.60.1.70790**, professions: `Blizzard_ProfessionsTemplates/
  Blizzard_ProfessionsRecipeSchematicForm.lua` (reagent slots read through
  `ProfessionsUtil.GetRecipeSchematic`, a wrapper over
  `C_TradeSkillUI.GetRecipeSchematic`), `Blizzard_Professions/
  Blizzard_ProfessionsInspectRecipe.lua` (a schematic opened from a recipe
  id alone), `Blizzard_ProfessionsTemplates/Camelot/Blizzard_Professions.lua`
  (`SetShowUnlearned(false)` after every list; no unlearned entry in the
  filter menu), `Blizzard_FrameXMLUtil/ProfessionsUtil.lua`
  (`CreateRecipeReagentsForAllBasicReagents`), and the generated documents
  `TradeSkillUIDocumentation.lua` / `TradeSkillUITypesDocumentation.lua`
  (`CraftingRecipeSchematic`, `CraftingReagentSlotSchematic`). No stock code
  maps a recipe item to its spell: `Blizzard_ProfessionsTemplates/
  Blizzard_Professions.lua` maps an item to a recipe for recrafting only, by
  GUID. TSM builds its recipe data by scanning the open profession window
  (`LibTSMWoW/Source/API/TradeSkill.lua`: `GetFilteredRecipeIDs` →
  `GetRecipeSchematic`); OribosExchange has no reagent logic.
