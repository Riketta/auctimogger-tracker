local _, A = ...
A.Core = A.Core or {}
A.Core.Reagents = A.Core.Reagents or {}

-- Core/reagents/service.lua - the ports and the orchestrator of the reagents
-- subsystem (pure Lua, SPEC 7.12.2 and 7.12.3).
--
-- This is the one object the tooltip adapter knows: a contributor it asks
-- once per hook for a set, and then for rows at whichever detail level. The
-- sources answer in the composition root's order behind their switches; the
-- first recipe wins, a source that raises is skipped for that call, reported
-- once per session and asked again. The set carries everything the rows need,
-- so the Shift rebuild never asks again. Nothing here reads a game global or
-- a clock: the prices and the records arrive as functions, the report sink as
-- a function.
--
-- Shapes (SPEC 7.12.2):
--   AmdbReagent        { name, qty, item }          item nil: unpriced
--   AmdbRecipe         { origin, crafted, craftedName, makes, reagents }
--   AmdbReagentSet     { recipe, prices, outputReference }
--   AmdbReagentQuery   { itemID, lines }

---@type AmdbSettingsModule
local Settings = A.Core.Settings
---@type AmdbReagentsRowsModule
local Rows = A.Core.Reagents.Rows

---@class AmdbReagent
---@field name string as spelled
---@field qty integer units per make, at least 1
---@field item integer|nil the resolved id; nil: unpriced

---@class AmdbRecipe
---@field origin string the source's name: "book" or "tooltip"
---@field crafted integer|nil the output's item id
---@field craftedName string|nil its display name as the tooltip spelled it
---@field makes integer units one make yields; 1 when unknown
---@field reagents AmdbReagent[] in the source's order

---@class AmdbReagentSet
---@field recipe AmdbRecipe
---@field prices table<integer, integer> item id -> latest p05, the priced reagents only
---@field outputReference integer|nil the crafted item's reference value, when known

---@class AmdbReagentQuery
---@field itemID integer|nil nil for a battle pet: every source answers nil
---@field lines string[]|nil the owner tooltip's left column, blank lines included; nil when unknown

---@class AmdbReagentSource
---@field name string
---@field lookup fun(self: AmdbReagentSource, query: AmdbReagentQuery, market: AmdbMarket|nil): AmdbRecipe|nil

---@class AmdbNameResolver
---@field resolve fun(self: AmdbNameResolver, name: string, market: AmdbMarket|nil): integer|nil

---@class AmdbReagentPrices
---@field latest fun(self: AmdbReagentPrices, itemID: integer, market: AmdbMarket): integer|nil

---@class AmdbReagentContributor
---@field resolve fun(self: AmdbReagentContributor, itemID: integer|nil, lines: string[]|nil, market: AmdbMarket|nil): AmdbReagentSet|nil
---@field rows fun(self: AmdbReagentContributor, set: AmdbReagentSet|nil, context: AmdbTipContext): AmdbTipRow[]|nil

---@class AmdbReagentSourceEntry
---@field source AmdbReagentSource
---@field enabled (fun(): boolean)|nil read at every lookup; absent: always on

---@class AmdbReagentsDeps
---@field sources AmdbReagentSourceEntry[] in priority order
---@field prices AmdbReagentPrices
---@field recordOf fun(itemID: integer): AmdbRecord|nil the primary market's record
---@field say (fun(text: string, level: string))|nil where a raising source is reported once; absent: silent

---@class AmdbReagents
---@field sources AmdbReagentSourceEntry[]
---@field prices AmdbReagentPrices
---@field recordOf fun(itemID: integer): AmdbRecord|nil
---@field say (fun(text: string, level: string))|nil
---@field reported table<string, boolean> source names already reported this session
local Reagents = {}
Reagents.__index = Reagents

---@class AmdbReagentsServiceModule
---@field new fun(deps: AmdbReagentsDeps): AmdbReagents
---@field chain fun(resolvers: AmdbNameResolver[]): AmdbNameResolver
local Module = {}
A.Core.Reagents.Service = Module

---@param deps AmdbReagentsDeps
---@return AmdbReagents reagents the contributor
function Module.new(deps)
    return setmetatable({
        sources = deps.sources or {},
        prices = deps.prices,
        recordOf = deps.recordOf,
        say = deps.say,
        reported = {},
    }, Reagents)
end

--- One resolver that asks its members in order and answers the first id.
--- Builds nothing until asked; the members keep their own caches.
---@param resolvers AmdbNameResolver[]
---@return AmdbNameResolver chain
function Module.chain(resolvers)
    return {
        resolve = function(_, name, market)
            for index = 1, #resolvers do
                local member = resolvers[index]
                local id = member:resolve(name, market)
                if id ~= nil then
                    return id
                end
            end
            return nil
        end,
    }
end

--- Reports a raising source once per session, through the sink when there is one.
---@param name string|nil the source's name
---@param err any what the source raised
function Reagents:reportSource(name, err)
    local key = type(name) == "string" and name or "?"
    if self.reported[key] then
        return
    end
    self.reported[key] = true
    if self.say ~= nil then
        pcall(self.say, "reagent source " .. key .. " raised (reported once): " .. tostring(err), "bad")
    end
end

--- Whether a source is switched on; a switch that raises reads as off.
---@param entry AmdbReagentSourceEntry
---@return boolean on
local function isEnabled(entry)
    local switch = entry.enabled
    if switch == nil then
        return true
    end
    local ok, on = pcall(switch)
    return ok and on == true
end

--- The reagents of an item, or nil: a battle pet has none, and nothing answers
--- without a market. Sources answer in order; the first recipe wins.
---@param itemID integer|nil
---@param lines string[]|nil
---@param market AmdbMarket|nil
---@return AmdbReagentSet|nil set
function Reagents:resolve(itemID, lines, market)
    if itemID == nil or market == nil then
        return nil
    end
    local query = { itemID = itemID, lines = lines }
    local recipe = nil
    for index = 1, #self.sources do
        local entry = self.sources[index]
        if isEnabled(entry) then
            local ok, answer = pcall(entry.source.lookup, entry.source, query, market)
            if ok then
                if type(answer) == "table" then
                    recipe = answer
                    break
                end
            else
                self:reportSource(entry.source.name, answer)
            end
        end
    end
    if recipe == nil then
        return nil
    end
    local set = { recipe = recipe, prices = {}, outputReference = nil }
    for index = 1, #recipe.reagents do
        local item = recipe.reagents[index].item
        if item ~= nil then
            local ok, price = pcall(self.prices.latest, self.prices, item, market)
            if ok and type(price) == "number" then
                set.prices[item] = price
            end
        end
    end
    if recipe.crafted ~= nil then
        local ok, record = pcall(self.recordOf, recipe.crafted)
        if ok and type(record) == "table" then
            set.outputReference = record:reference()
        end
    end
    return set
end

--- The rows of a set at the context's level: nothing without a set, and
--- nothing while the `reagents` line is off. The line toggle is applied here,
--- at render, so switching it needs no new hook.
---@param set AmdbReagentSet|nil
---@param context AmdbTipContext
---@return AmdbTipRow[]|nil rows
function Reagents:rows(set, context)
    if set == nil or type(context) ~= "table" then
        return nil
    end
    if not Settings.isLineOn(context.settings, "reagents") then
        return nil
    end
    return Rows.build(set, context)
end

return Module
