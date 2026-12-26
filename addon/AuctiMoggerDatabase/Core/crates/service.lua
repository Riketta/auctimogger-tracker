local _, A = ...
A.Core = A.Core or {}
A.Core.Crates = A.Core.Crates or {}

-- Core/crates/service.lua - the ports and the orchestrator of the crates
-- subsystem (pure Lua, SPEC 7.13.2 and 7.13.3).
--
-- The one object the tooltip adapter knows as a contributor: asked once per
-- hook for a crate's priced bundles, then for rows at whichever detail level.
-- One source, the parser; the prices arrive as a function, the latest p05 as
-- the reagent rows price theirs. The set carries everything the rows need, so
-- the Shift rebuild never asks again. A source that raises is left to the
-- adapter, which reports it once and detaches the contributor. Nothing here
-- reads a game global or a clock.
--
-- Shapes (SPEC 7.13.2):
--   AmdbCrateBundle    { name, qty, item }          item nil: unpriced
--   AmdbCrate          { bundles }
--   AmdbCrateSet       { crate, prices }
--   AmdbCrateQuery     { itemID, lines }

---@type AmdbSettingsModule
local Settings = A.Core.Settings
---@type AmdbCratesRowsModule
local Rows = A.Core.Crates.Rows

---@class AmdbCratePrices
---@field latest fun(self: AmdbCratePrices, itemID: integer, market: AmdbMarket): integer|nil

---@class AmdbCrateSet
---@field crate AmdbCrate
---@field prices table<integer, integer> item id -> latest p05, the priced bundles only

---@class AmdbCratesDeps
---@field source AmdbCrateSource
---@field prices AmdbCratePrices

---@class AmdbCrates
---@field source AmdbCrateSource
---@field prices AmdbCratePrices
local Crates = {}
Crates.__index = Crates

---@class AmdbCratesServiceModule
---@field new fun(deps: AmdbCratesDeps): AmdbCrates
local Module = {}
A.Core.Crates.Service = Module

---@param deps AmdbCratesDeps
---@return AmdbCrates crates the contributor
function Module.new(deps)
    return setmetatable({ source = deps.source, prices = deps.prices }, Crates)
end

--- The crate an item is, every resolvable bundle priced, or nil: a battle
--- pet has none, and nothing answers without a market or without lines.
---@param itemID integer|nil
---@param lines string[]|nil
---@param market AmdbMarket|nil
---@return AmdbCrateSet|nil set
function Crates:resolve(itemID, lines, market)
    if itemID == nil or market == nil then
        return nil
    end
    local crate = self.source:lookup({ itemID = itemID, lines = lines }, market)
    if type(crate) ~= "table" then
        return nil
    end
    local prices = {}
    for index = 1, #crate.bundles do
        local item = crate.bundles[index].item
        if item ~= nil and prices[item] == nil then
            prices[item] = self.prices:latest(item, market)
        end
    end
    return { crate = crate, prices = prices }
end

--- The rows of a set at the context's level; nil without a set, or with the
--- `crates` line switched off.
---@param set AmdbCrateSet|nil
---@param context AmdbTipContext
---@return AmdbTipRow[]|nil rows
function Crates:rows(set, context)
    if set == nil or type(context) ~= "table" then
        return nil
    end
    if not Settings.isLineOn(context.settings, "crates") then
        return nil
    end
    return Rows.build(set, context)
end

return Module
