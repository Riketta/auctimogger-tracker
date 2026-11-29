local _, A = ...
A.Core = A.Core or {}
A.Core.Reagents = A.Core.Reagents or {}

-- Core/reagents/tooltip_source.lua - the reagent source over the recipe
-- tooltip's own text (pure Lua, SPEC 7.12.4).
--
-- On the Forever client a recipe item's tooltip carries the crafted item's
-- own block, a `Use: Teaches you how to <verb> <name>.` line and, right after
-- it, the reagents as plain text: `Bolt of Runecloth (7), Ironweb Spider Silk
-- (2), Rugged Leather (4), Rune Thread` - a bare name is one unit (SPEC,
-- Appendix A). The crafted item may carry a `Use:` line of its own above the
-- recipe's - a potion's effect - so every `Use:` line is tried, and the
-- recipe's is the first followed by a line that resolves. Names, never ids, so
-- every piece is resolved through an
-- `AmdbNameResolver`; a piece that resolves to nothing is merged with the
-- next, which is how a name with a comma inside survives. At least one piece
-- must resolve, or the source answers nil: a line that merely follows `Use:`
-- is not a recipe (a summon toy has one too). Nothing here reads a game
-- global or a clock: the lines and the `Use:` label arrive from the adapter.

---@class AmdbTooltipSource
---@field name string the source's name, "tooltip"
---@field resolver AmdbNameResolver
---@field useLabel string the client's `Use:` label

---@class AmdbTooltipSourceDeps
---@field resolver AmdbNameResolver
---@field useLabel string|nil the client's label; "Use:" when absent

---@class AmdbTooltipSourceModule
---@field new fun(deps: AmdbTooltipSourceDeps): AmdbTooltipSource
local Module = {}
A.Core.Reagents.TooltipSource = Module

local TooltipSource = { name = "tooltip" }
TooltipSource.__index = TooltipSource

local DEFAULT_LABEL = "Use:"

---@param text any
---@return string trimmed
local function trim(text)
    return (type(text) == "string" and text or ""):match("^%s*(.-)%s*$")
end

--- Every `Use:` line in order, with the trigger text after the label. A
--- crafted item can carry one of its own above the recipe's - a potion's
--- effect, a device's - so the recipe's is not always the first.
---@param lines string[]
---@param label string
---@return table[] uses `{ index, trigger }`, ascending
local function useLines(lines, label)
    local out = {}
    local width = #label
    for index = 1, #lines do
        local text = trim(lines[index])
        if text:sub(1, width) == label then
            out[#out + 1] = { index = index, trigger = trim(text:sub(width + 1)) }
        end
    end
    return out
end

--- How many of the resolved pieces name an item.
---@param reagents AmdbReagent[]
---@return integer resolved
local function resolvedCount(reagents)
    local resolved = 0
    for index = 1, #reagents do
        if reagents[index].item ~= nil then
            resolved = resolved + 1
        end
    end
    return resolved
end

--- The first non-blank line after the first blank line: where a recipe
--- tooltip names the crafted item, whatever the locale.
---@param lines string[]
---@return string|nil name
local function firstAfterBlank(lines)
    local blank = nil
    for index = 1, #lines do
        if trim(lines[index]) == "" then
            blank = index
            break
        end
    end
    if blank == nil then
        return nil
    end
    for index = blank + 1, #lines do
        local text = trim(lines[index])
        if text ~= "" then
            return text
        end
    end
    return nil
end

--- The reagent line as pieces: `name (n)` is a name and a quantity, a bare
--- name is one unit. Split on commas; a name with a comma inside is mended
--- by the resolution.
---@param text string
---@return table[] pieces `{ name, qty }`, in order
local function pieces(text)
    local out = {}
    for piece in text:gmatch("[^,]+") do
        local name, qty = trim(piece):match("^(.-) %((%d+)%)$")
        if name ~= nil then
            out[#out + 1] = { name = name, qty = tonumber(qty) }
        else
            out[#out + 1] = { name = trim(piece), qty = 1 }
        end
    end
    return out
end

--- Resolves every piece through the resolver, merging a piece that resolves
--- to nothing with the ones after it until one mends it: an unresolved piece
--- stays, unpriced, and the next piece gets its own turn.
---@param list table[] the pieces
---@param resolver AmdbNameResolver
---@param market AmdbMarket|nil
---@return AmdbReagent[] reagents
local function resolvePieces(list, resolver, market)
    local out = {}
    local index = 1
    while index <= #list do
        local piece = list[index]
        local name, qty = piece.name, piece.qty
        local item = resolver:resolve(name, market)
        local cursor = index
        while item == nil and cursor < #list do
            cursor = cursor + 1
            local merged = name .. ", " .. list[cursor].name
            local tried = resolver:resolve(merged, market)
            if tried ~= nil then
                item, name, qty = tried, merged, list[cursor].qty
                break
            end
        end
        if item == nil then
            cursor, name, qty = index, piece.name, piece.qty
        end
        out[#out + 1] = { name = name, qty = qty, item = item }
        index = cursor + 1
    end
    return out
end

---@param deps AmdbTooltipSourceDeps
---@return AmdbTooltipSource source
function Module.new(deps)
    local label = deps.useLabel
    if type(label) ~= "string" or label == "" then
        label = DEFAULT_LABEL
    end
    return setmetatable({ resolver = deps.resolver, useLabel = label }, TooltipSource)
end

--- The recipe a recipe tooltip spells out, or nil when the lines carry none.
---@param query AmdbReagentQuery
---@param market AmdbMarket|nil
---@return AmdbRecipe|nil recipe
function TooltipSource:lookup(query, market)
    local lines = query ~= nil and query.lines or nil
    if lines == nil or #lines == 0 or market == nil then
        return nil
    end
    -- Every `Use:` line in turn: the reagent line is the first one after a
    -- `Use:` whose pieces resolve. The crafted item's own `Use:` (a potion's
    -- effect) is followed by a requirement line, which names nothing and is
    -- passed over; the first in-game potion showed the first `Use:` taken.
    local reagents, trigger = nil, nil
    for _, use in ipairs(useLines(lines, self.useLabel)) do
        local reagentLine = lines[use.index + 1]
        if trim(reagentLine) ~= "" then
            local tried = resolvePieces(pieces(reagentLine), self.resolver, market)
            if resolvedCount(tried) > 0 then
                reagents, trigger = tried, use.trigger
                break
            end
        end
    end
    if reagents == nil then
        return nil
    end

    -- The crafted item: the line after the blank one, else the trigger's
    -- suffix on an English client. Named only once it resolves: a name without
    -- an id is nothing the rows can show.
    local crafted, craftedName = nil, nil
    local afterBlank = firstAfterBlank(lines)
    if afterBlank ~= nil then
        crafted = self.resolver:resolve(afterBlank, market)
    end
    if crafted ~= nil then
        craftedName = afterBlank
    elseif trigger ~= nil then
        local suffix = trigger:match("^[Tt]eaches you how to %a+ (.-)%.?$")
        if suffix ~= nil then
            crafted = self.resolver:resolve(suffix, market)
            craftedName = crafted ~= nil and suffix or nil
        end
    end
    return {
        origin = self.name,
        crafted = crafted,
        craftedName = craftedName,
        makes = 1,
        reagents = reagents,
    }
end

return Module
