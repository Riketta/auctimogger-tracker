# AuctiMogger Database

An in-game World of Warcraft addon that shows the auction house data of
[auctimogger-tracker](https://github.com/Riketta/auctimogger-tracker) on every
item tooltip: the cheapest buyout right now, what the item sells for, how
often it sells, its 30-day low, the profit in crafting it and where it ranks
among the tracker's deals — and the same item on your other realms. On a
recipe, or an item the tracker's recipe book crafts, it also prices the
reagents.

The game's own tooltip is never modified. The addon adds a panel of its own
beside it.

- One packed market file per realm, up to six loaded side by side.
- The reagents of a recipe at their latest price — read from the recipe
  item's own tooltip, or from the tracker's recipe book.
- No auction house queries and nothing saved: market data lives in the files
  alone and never reaches SavedVariables.
- Ships with the tracker: the server embeds the addon, so what it serves
  always matches the feed it produces.
- Targets Forever (interface 16001) and retail (120100). Retail is untested
  in game.

[SPEC.md](SPEC.md) is the technical contract. This file is the guide.

## Contents

1. [Install](#install)
2. [Keep the data fresh](#keep-the-data-fresh)
3. [The tooltip](#the-tooltip)
4. [Commands](#commands)
5. [Options panel](#options-panel)
6. [Troubleshooting](#troubleshooting)
7. [For addon authors](#for-addon-authors)
8. [For developers](#for-developers)

## Install

You need the addon folder and at least one market file, both from a tracker
of this version.

**With the tracker binary**, on the machine with the game client:

```sh
auctimogger-tracker addon-sync --url https://tracker.example \
    --addons-dir "<wow>/Interface/AddOns"
```

This writes the addon into `AddOns/AuctiMoggerDatabase/` and one market per
free slot: every target the tracker reports, in its order.
`--market <target>=<slot>` pins a market to a slot, `--dry-run` reports and
writes nothing, and every download is verified before it replaces a file.

**By hand:**

1. Copy [`AuctiMoggerDatabase/`](AuctiMoggerDatabase/) from this repository —
   or the folder inside a release's `AuctiMoggerDatabase.zip` — into
   `<wow>/Interface/AddOns/`. `<wow>` is the client root, the folder that
   holds `Interface/`.
2. Download one market per slot, `Market1.lua` to `Market6.lua`:

   ```sh
   cd "<wow>/Interface/AddOns/AuctiMoggerDatabase"
   curl -sf -o Market1.lua 'https://tracker.example/feed.lua?target=forever-eu-pvp-alliance'
   curl -sf -o Market2.lua 'https://tracker.example/feed.lua?target=forever-eu-pvp-horde'
   ```

   In Windows PowerShell write `curl.exe`: `curl` is an alias for a different
   command there.

3. Enable **AuctiMogger Database** in the AddOns list at character select and
   log in. After replacing a market file, `/reload`.

The first login prints one status line in chat:

```
AuctiMogger Database: 2 markets · primary forever-eu-pvp-alliance · data 25m old
```

With several markets loaded and none chosen yet, the line asks you to pick
this character's primary market:

```
/amdb market forever-eu-pvp-alliance
```

The primary market is the one the tooltip reads and the one the AuctiMogger
sniper values on. It is saved per character.

> A market file downloaded into a git checkout of this repository overwrites a
> tracked placeholder and shows as modified. `git checkout` restores it.

## Keep the data fresh

A market file is a snapshot and the addon never refreshes it. To update,
download the files again (or run `addon-sync` again) and `/reload`.

The age never hides. The tooltip header shows it and `/amdb status` lists it
for every market:

| Age | Color |
|---|---|
| under 2 hours | muted |
| 2 to 12 hours | yellow |
| 12 to 24 hours | orange |
| over 24 hours | red, marked `stale` |

A stale market still shows its tooltips, flagged. `GetSpans` answers nothing
for it, so an addon that values on spans gets no stale evidence.

Right after the tracker was updated, its feed routes answer 404 until its first
cycle has published the new format. That is deliberate: a file the previous
version published cannot be read by this addon.

## The tooltip

Hover an item — in your bags, bank, mail, a chat link or an auction house row.
With the standard preset and every optional line on, the panel reads:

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

The panel sits to the right of the game's tooltip and flips to its left when
the screen's edge is near. A line without data is left out, and a tooltip the
client reports as collapsed shows the three bold lines only.

A block of its own sits under the panel for what the addon can say about an
item beyond its market rows — on a recipe item or a crafted item the
[Reagents](#reagents) summary, on a Waylaid Crate the [Crates](#crates) line,
one line each at the standard level:

```
 Reagents                   310g -> +92g 10s  +30%  (p05 cost · 4 reagents · output 402g 10s)
```

```
 Crate                      62g 50s  (20 Thick Leather · cheapest of 2 · p05)
```

Blocks follow the panel to whichever side it takes; when the screen's bottom
is near they stack above it instead, and a block that fits nowhere is left
out, the lowest first, until the owner moves. An item the market has no
record of — a bind-on-pickup recipe, say — still gets its block: alone,
under the header, which names the market and its age.

| Line | Meaning |
|---|---|
| Header | The market the record comes from, and its age. |
| **Min buyout** | The cheapest unit price listed now, and how many units sit at exactly that price. Not listed but seen today: `none listed · seen today …`. Otherwise `not listed`. |
| Live p05 | The price under which the cheapest 5% of the listings in the newest snapshot sit — the sniping level, read off the same dump as the min buyout. With twenty listings or fewer it equals the min buyout. |
| **Market value** | What the tracker values the item at, and where that comes from: the 14-day sold median (`sold`) once at least three priced units sold, else the 7-day listing median (`listed`), else the median of a longer window (named). The signed percent is today's listing median against the previous six days. |
| **Sale rate (14d)** | The share of the fortnight's listings that sold, with the counts behind it. Without a 14-day rate the line reads `Sale rate (180d)`. |
| Sold | Units sold per day, and how long the listed supply lasts at that pace (`supply ∞` when the figure is unbounded). |
| Last sale | `today`, `1d ago`, `Nd ago`. |
| Last listed | How many days ago the item was last seen on the auction house — another question than when it last sold. It shows beside `not listed` too, which is where it says most. |
| 30-day low | The lowest ask of the previous 30 days, and on how many of those days the lowest ask was higher than today's floor. |
| 30 days | The lowest daily ask of the previous 30 days, oldest first. |
| Crafting | What one make costs in reagents, the profit at the market value after the auction house cut, and that profit times the sale rate. Losses in red. |
| Deal | For a live deal: its rank among the category's deals, how far under the market value it is, and its score. |
| Other markets | One line per other loaded market that has the item: its market value and the difference against the primary's. |

Hold **Shift** to replace the optional lines with the detail block:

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

Items are tracked by item id, so variants of a gear piece (item level, suffix)
share one record. Battle pets are looked up by species.

Hold **Ctrl** to take the panel down while the key is held; it comes back when
you release, at the level Shift says then. The game's own tooltip is never
touched, and nothing of this is a setting.

**Presets.** `standard` shows everything above; `basic` keeps the three bold
lines. Every other line can be switched on or off on its own.

**Coin icons.** `/amdb coins on` (or the panel's box) draws every price as the
client's own gold, silver and copper icons instead of `380g 50s` text, in the
tooltip and in chat. It needs a client with `GetMoneyString`; without it the
command says so and prices stay as text.

### Reagents

Two things carry a recipe's reagents, and the addon asks both:

- **The recipe book.** The tracker's recipe file (`[crafts].recipes`) ships
  inside every market file, and an item it crafts gets its reagents from the
  book — exact, with every reagent's item id. This answers first.
- **The recipe item's own tooltip.** A `Pattern: …`, a `Recipe: …`, anything
  whose tooltip says `Use: Teaches you …` over a reagent line: the addon reads
  that line and turns each reagent's *name* into an item id through the market
  file's `names`, then through the client's item cache. A reading is a
  heuristic with a switch of its own, below.

Both answer for an item the auction house never listed as well: the block then
stands alone, under the header, with no market rows above it.

Every reagent is priced at its **latest p05**: `Live p05`, else the newest
span's. The sum is labelled a **p05 cost** on purpose — what one make would
cost if every unit filled at the 5th percentile. That is the sniping level,
not the `Crafting` line's cost, which prices each reagent at its 7-day value
or, where the book crafts it, at whichever of that and its craft cost is
lower. Once every reagent is priced and the output's value is known, the
**profit** follows the sum — the output's market value less the p05 cost,
as an amount and as the percent returned on the cost (`+92g 10s  +30%`: the
reagents cost 310g, the output sells for 402g 10s). It is before the auction
house's cut, which the addon cannot know, where the `Crafting` line's profit
is after it. A loss reads in red. A reagent the market never priced keeps
its name with a dim `—`; the summary then says `N of M reagents` and no
profit is guessed over part of a cost — or `unpriced` when nothing is
priced. Hold **Shift** for one line per reagent:

```
 Reagents (p05)             12g 54s
   Bolt of Runecloth  ×7     7g
   Ironweb Spider Silk ×2   3g 20s
   Rugged Leather  ×4        2g 14s
   Rune Thread               20s
 Profit                     +7g 46s  +59%
 Crafts                     Runecloth Shoulders  20g
```

`Crafts` names a recipe item's output with its market value; `×qty` is left
out for a single unit. A recipe that yields more than one shows `×N` after
the output and counts it in the profit.

The block is one of the optional lines: `/amdb reagents on|off`, the panel's
`Reagents` box, the presets and `/amdb lines` all reach it — in a frame of its
own under the panel, with **Shift** its full block. The tooltip
reading has its own switch, `/amdb reagents tooltip on|off` (the panel's
**Parse recipe tooltips** box): off, the book still answers and a recipe
item shows nothing. `/amdb reagents` alone prints the state — the two
switches, the primary market's name and recipe counts, and the size of the
client's item index, which the addon builds in the background after the
first name the market file lacked.

Two things to know. The block shows for an item the primary market has no
record for too — a bind-on-pickup recipe, say: alone, under the panel's
header, with no market rows above it. And the tooltip reading is anchored on
the game's layout — the reagent line is the one above `Requires <profession>
(<skill>)` — so it shows the reagents by name even before a price resolves
(an older market file without `names`, or a reagent the market never saw); a
tooltip laid out another way is passed over, not guessed at.

### Crates

A Waylaid Crate is filled with any one of the bundles its tooltip lists —
`Use: Fill the crate with any bundle from the following list:`, then a row a
bundle, `- 40 Runecloth`, `- 20 Thick Leather`. The addon reads that list,
turns each name into an item id the way the reagents do, prices each bundle
at its **latest p05** times its quantity, and names the cheapest:

```
 Crate                      62g 50s  (20 Thick Leather · cheapest of 2 · p05)
```

Hold **Shift** for every bundle, the cheapest's cost in green and the
cheapest named again:

```
 Crate bundles (p05)        cheapest  62g 50s
   40 Runecloth             1g 20s  ×40  48g
   20 Thick Leather         3g 10s  ×20  62g 50s
 Cheapest                   20 Thick Leather  62g 50s
```

Only a bundle the market priced can be the cheapest — one the auction house
never saw is not for sale; it shows a dim `—` and `N unpriced` on the summary.
There is no profit: a filled crate binds to you. The block is one of the
optional lines: `/amdb crates on|off`, the panel's `Crates` box, the presets
and `/amdb lines` all reach it. It is its own island, like the reagents,
registered after them, so an item both answer gets a block each (SPEC 7.13).

## Commands

`/amdb`, alias `/auctimoggerdb`.

| Command | Effect |
|---|---|
| `on` / `off` | The master switch. |
| `status` | Every market (slot, target, records, age), the primary market, the switch and the preset; then anything that failed to load and any client surface the addon lacks. |
| `market` | List the loaded markets. |
| `market <target>` | Choose this character's primary market. |
| `lines` | List the optional lines and their state. |
| `basic` / `standard` | Presets: the optional lines all off / all on. |
| `<line> on` / `<line> off` | One optional line: `p05`, `sold`, `lastSale`, `listed`, `low`, `sparkline`, `craft`, `reagents`, `crates`, `deal`, `markets`. |
| `shift on` / `shift off` | Whether Shift shows the detail block. |
| `coins on` / `coins off` | Prices as coin icons instead of text. |
| `reagents` | The reagent lines' state: the two switches below, the primary market's name and recipe counts, and the size of the client's item index. |
| `reagents on` / `reagents off` | The `Reagents` line and its Shift block. |
| `reagents tooltip on` / `reagents tooltip off` | Whether a recipe item's own tooltip is read for reagents. The recipe book still answers. |
| `decode <item>` | Debug: every decoded field of the item, from an id, a link or an `item:` string. An absent field prints `-`. |
| `help` | The list above. |

`/amdb` alone and `help` print the list. Settings are saved as you change them
and shared across the account; the primary market is per character.

## Options panel

Interface → Options → AddOns → AuctiMogger Database: the master switch, the
presets, one checkbox per optional line (`Reagents` and `Crates` among them), the Shift
detail, the coin icons, the **Parse recipe tooltips** switch and the
primary-market picker. The panel and the command change the same settings
through the same path, so a change made in one shows in the other without a
reload.

A client without the settings API gets no panel and says so once at login;
the command covers everything.

## Troubleshooting

| Chat says | What it means | What to do |
|---|---|---|
| `no market data — copy the tracker's feed.lua over Market1.lua` | No slot file holds a market. | Install a market file. |
| `a version 3 tracker feed is in a market slot and was not read — …` | A slot file holds the old feed format, usually one downloaded before an updated tracker had published again. | Update the tracker, wait for its first cycle, then download the market again over that slot — the file that opens with `AuctiMoggerTrackerFeed`. |
| `several markets loaded, pick one: /amdb market <id>` | More than one market is loaded and this character has no primary market. | `/amdb market <target>`. |
| `<market> is 2d old — resync` | A market other than the primary is over 24 hours old. | Download it again and `/reload`. |
| `rejected: …` | A slot file is not a feed this version reads: another version, a malformed header, a clock more than five minutes ahead, or a truncated download. | Update the tracker, then download again. |
| `replaces slot N` | The same market arrived from two slots; the later slot won. | Delete one of the two files. |
| `dropped: N` | N records of a market failed to decode and were skipped; the rest loaded. | Update the tracker, then download again. |
| `<market>: N name(s), M recipe(s) dropped (malformed sections)` | Entries of the market file's `names` or `recipes` section failed to parse and were skipped; the records loaded and the rest of both sections is in use. | Update the tracker, then download again. |
| `no options panel on this client — the /amdb command covers everything` | The client has no settings API. | Use `/amdb`. |
| `this client has no GetMoneyString: prices stay in text` | The client cannot draw coin icons. | Leave prices as text. |

`/amdb status` repeats all of it.

## For addon authors

The addon publishes one global, `AuctiMoggerDatabase`, and one global
function, `GetAuctionBuyout`. Load it first with
`## OptionalDeps: AuctiMoggerDatabase` in your TOC, and guard the global: it
is nil when the addon is absent or disabled.

| Function | Result |
|---|---|
| `VERSION`, `FEED_VERSION` | The addon's version, and the feed version it reads. |
| `GetMarketInfo(item, opts)` | One item of the primary market, or `nil`. |
| `GetSpans(item, category)` | The per-window statistics, or `nil` when the item is unknown or the market is stale. |
| `GetMarkets()` | Every loaded market: `target`, `slot`, `records`, `generatedAt`, `ageSeconds`, `stale`. |
| `GetPrimaryMarket()` | The primary market's target id, or `nil`. |
| `OnUpdate(callback)` | Runs `callback` at login and on every market change. Returns a function that unsubscribes. |
| `GetAuctionBuyout(item)` | The market value in copper — the convention other price addons read. When it has no value, it chains to a `GetAuctionBuyout` defined before it. |

`item` is an item id, an item link or an `item:` string. A pet takes a
`battlepet:` link, or a species id with `opts.species`. `opts.category` and
`opts.market` are optional and select another pool or another market.

`GetMarketInfo` returns a fresh, flat table — `floorNow`, `floorQty`,
`listedNow`, `p05Now`, `daysSinceListed`, `value`, `valueSource`, `trend`, `saleRate`,
`saleRate180d`, `low30`, `craft`, `deal`, `stale`, `ageSeconds` and the rest —
with `nil` for every field the tracker has no evidence for. Keep what you
need: the next call builds a new one.

```lua
local Database = AuctiMoggerDatabase
local info = Database and Database.GetMarketInfo(194784)
if info and not info.stale then
    print(info.value, info.floorNow, info.saleRate)
end
```

## For developers

```
AuctiMoggerDatabase/   the deployable addon: the TOC, bootstrap.lua, Core/,
                        Adapters/ and the six slot placeholders
spec/                  the busted specs
scripts/               ci_local.sh, bootstrap-tools.sh and the guards they run
tools/                 gitignored: StyLua and LuaLS, fetched by bootstrap-tools.sh
SPEC.md                the contract: the feed format, every module, the test plan
```

`Core/reagents/` is the reagent lines' subsystem and `Core/crates/` the crate
line's, each built as an island: the core defines the ports, and a block of
`bootstrap.lua` wires each into the tooltip as a contributor — a section
frame of its own, in registration order. Both read names out of a tooltip
and share the resolver for it: `Core/feed_names.lua` (the feed's `names`)
chained to `Adapters/item_index.lua` (the client's item cache), built once
in `bootstrap.lua` and handed to both. Each island is switched off by a line
key, deleted as a folder and a wiring block, and swapped by implementing its
source port (SPEC 7.12, 7.13).

Every gate green before a commit:

```sh
bash addon/scripts/bootstrap-tools.sh   # once, on Windows: StyLua and LuaLS into tools/
bash addon/scripts/ci_local.sh          # from anywhere
```

`ci_local.sh` runs StyLua, luacheck, busted, the TOC coverage guard, the
compat manifest guard and LuaLS with the versions CI pins: Lua 5.1,
luacheck 1.2.0, busted 2.2.0, StyLua 2.6.0 and lua-language-server 3.19.1. On
Windows the Unix gates run in WSL, with the rocks installed under
`~/.luarocks`. Without rocks, `lua scripts/run_tests.lua` from this folder
runs the specs with a plain Lua interpreter.

- Every game API the addon touches is listed in a tier of
  `AuctiMoggerDatabase/Adapters/compat.lua`; the guard fails the build on an
  unlisted one.
- A game API's name and shape are read from the client's generated API
  documentation and its own call sites before an adapter uses it, never from
  memory: the reagent index once waited on a `C_Item.GetItemInfoByID` that the
  Forever client does not have, and read a table where the client answers
  positionally.
- A new file in the deployable folder goes into the TOC and into the server's
  embedded bundle (`crates/server/src/addon_bundle.rs`). A test fails until
  folder, TOC and bundle agree.
- When `SPEC.md` and the code disagree, the code wins: fix the spec in the
  same change.
