local _, A = ...
A.Core = A.Core or {}
A.Core.Reagents = A.Core.Reagents or {}

-- Core/reagents/book_source.lua - the reagent source over the feed's `recipes`
-- section (pure Lua, SPEC 7.12.5).
--
-- The tracker's manual recipe book ships in every carrier (SPEC 5.13), one
-- line per crafted item, and the store parses it at commit. This source
-- answers with exact ids: a crafted item's tooltip shows its reagents even
-- where the game's tooltip says nothing about them. The display names come
-- from the `names` section when it has them, else the id stands in. A book
-- entry for an item the market does not export still answers. Nothing here
-- reads a game global or a clock.

---@class AmdbBookSource
---@field name string the source's name, "book"

---@class AmdbBookSourceModule
---@field new fun(): AmdbBookSource
local Module = {}
A.Core.Reagents.BookSource = Module

local BookSource = { name = "book" }
BookSource.__index = BookSource

--- The display name of an item, or its id as text.
---@param names table<integer, string>|nil
---@param itemID integer
---@return string name
local function nameOf(names, itemID)
    local name = names ~= nil and names[itemID] or nil
    return name ~= nil and name or tostring(itemID)
end

---@return AmdbBookSource source
function Module.new()
    return setmetatable({}, BookSource)
end

--- The recipe the book holds for the item, or nil when it holds none.
---@param query AmdbReagentQuery
---@param market AmdbMarket|nil
---@return AmdbRecipe|nil recipe
function BookSource:lookup(query, market)
    local itemID = query ~= nil and query.itemID or nil
    if itemID == nil or market == nil then
        return nil
    end
    local recipes = market.recipes
    local line = type(recipes) == "table" and recipes[itemID] or nil
    if line == nil then
        return nil
    end
    local names = market.names
    local reagents = {}
    for index = 1, #line.reagents do
        local reagent = line.reagents[index]
        reagents[index] = { name = nameOf(names, reagent.item), qty = reagent.qty, item = reagent.item }
    end
    return {
        origin = self.name,
        crafted = itemID,
        craftedName = nameOf(names, itemID),
        makes = line.makes,
        reagents = reagents,
    }
end

return Module
