local _, A = ...
A.Core = A.Core or {}
A.Core.Reagents = A.Core.Reagents or {}

-- Core/reagents/rows.lua - the reagent rows (pure Lua, SPEC 7.12.7).
--
-- One resolved set (SPEC 7.12.2) becomes the rows the attached frame renders
-- beside the tooltip's own: a summary line at the standard level, the full
-- block under Shift. The prices are the latest p05 of each reagent, read from
-- the feed; their sum is labelled a p05 cost because it assumes every unit
-- fills at the 5th percentile, which a crafting cost does not. A reagent the
-- market never priced keeps its name and shows no price. Nothing here reads a
-- game global or a clock.

---@type AmdbFormatModule
local Format = A.Core.Format

---@class AmdbReagentsRowsModule
---@field build fun(set: AmdbReagentSet, context: AmdbTipContext): AmdbTipRow[]|nil
local Rows = {}
A.Core.Reagents.Rows = Rows

---@param text string
---@return string dim
local function dim(text)
    return Format.colorize("dim", text)
end

--- The p05 cost of one make, and how many of the reagents are priced.
---@param set AmdbReagentSet
---@return integer sum copper over the priced reagents
---@return integer priced
---@return integer count every reagent
local function total(set)
    local sum, priced = 0, 0
    local reagents = set.recipe.reagents
    for index = 1, #reagents do
        local item = reagents[index].item
        local price = item ~= nil and set.prices[item] or nil
        if price ~= nil then
            sum = sum + reagents[index].qty * price
            priced = priced + 1
        end
    end
    return sum, priced, #reagents
end

--- The standard level's one line (SPEC 7.6): the sum, then what it is.
---@param set AmdbReagentSet
---@return AmdbTipRow row
local function summaryRow(set)
    local sum, priced, count = total(set)
    local noun = count == 1 and "reagent" or "reagents"
    local parts = { priced < count and dim(priced .. " of " .. count .. " " .. noun) or dim(count .. " " .. noun) }
    if set.outputReference ~= nil then
        parts[#parts + 1] = dim("output " .. Format.money(set.outputReference))
    end
    local text
    if priced == 0 then
        text = dim("unpriced") .. dim("  (") .. table.concat(parts, dim(" · ")) .. dim(")")
    else
        text = Format.money(sum) .. dim("  (p05 cost · ") .. table.concat(parts, dim(" · ")) .. dim(")")
    end
    return { left = "Reagents", right = text }
end

--- One reagent line of the Shift block: the name two spaces in, `×qty` for
--- more than one, the latest p05 or a dim dash.
---@param reagent AmdbReagent
---@param price integer|nil
---@return AmdbTipRow row
local function reagentRow(reagent, price)
    local left = "  " .. reagent.name
    if reagent.qty > 1 then
        left = left .. "  ×" .. Format.count(reagent.qty)
    end
    return { left = left, right = price ~= nil and Format.money(price) or dim("—") }
end

--- The Shift block (SPEC 7.12.7): the total, one line per reagent, and the
--- output of a recipe item with its market value.
---@param set AmdbReagentSet
---@return AmdbTipRow[] rows
local function detailRows(set)
    local sum, priced = total(set)
    local rows = { { left = "Reagents (p05)", right = priced > 0 and Format.money(sum) or dim("—") } }
    local reagents = set.recipe.reagents
    for index = 1, #reagents do
        local reagent = reagents[index]
        local item = reagent.item
        rows[#rows + 1] = reagentRow(reagent, item ~= nil and set.prices[item] or nil)
    end
    local recipe = set.recipe
    if recipe.crafted ~= nil then
        local right = recipe.craftedName or tostring(recipe.crafted)
        if set.outputReference ~= nil then
            right = right .. dim("  " .. Format.money(set.outputReference))
        end
        rows[#rows + 1] = { left = "Crafts", right = right }
    end
    return rows
end

--- The rows of one set at the context's level: the summary line at the
--- standard level, the block under Shift, nothing for a collapsed owner.
---@param set AmdbReagentSet
---@param context AmdbTipContext
---@return AmdbTipRow[]|nil rows
function Rows.build(set, context)
    if set == nil or type(context) ~= "table" or context.collapsed then
        return nil
    end
    if context.shift then
        return detailRows(set)
    end
    return { summaryRow(set) }
end

return Rows
