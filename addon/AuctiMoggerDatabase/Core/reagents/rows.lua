local _, A = ...
A.Core = A.Core or {}
A.Core.Reagents = A.Core.Reagents or {}

-- Core/reagents/rows.lua - the reagent rows (pure Lua, SPEC 7.12.7).
--
-- One resolved set (SPEC 7.12.2) becomes the rows the attached frame renders
-- beside the tooltip's own: a summary line at the standard level, the full
-- block under Shift. The prices are the latest p05 of each reagent, read from
-- the feed; their sum is labelled a p05 cost because it assumes every unit
-- fills at the 5th percentile, which a crafting cost does not. Over a fully
-- priced recipe with a known output, the profit follows in the Crafting line's
-- manner - the output's value times what one make yields, less that cost, as
-- an amount and as the return on the cost - before the auction house's cut.
-- A reagent the market never priced keeps its name and shows no price, and a
-- profit is not guessed over part of a cost. Nothing here reads a game global
-- or a clock.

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

--- A result the way the Crafting line writes one (SPEC 7.6): a loss in bad,
--- a gain plain.
---@param copper number|nil
---@return string text
local function result(copper)
    if copper ~= nil and copper < 0 then
        return Format.colorize("bad", Format.moneySigned(copper) or "")
    end
    return Format.moneySigned(copper) or ""
end

--- A signed percent the same way.
---@param bp number|nil
---@return string text
local function resultPercent(bp)
    local text = Format.signedPercentBp(bp) or ""
    if bp ~= nil and bp < 0 then
        return Format.colorize("bad", text)
    end
    return text
end

--- `±money  ±N%`, the percent only when it exists.
---@param profit number
---@param bp number|nil
---@return string text
local function profitText(profit, bp)
    local text = result(profit)
    if bp ~= nil then
        text = text .. "  " .. resultPercent(bp)
    end
    return text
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

--- The profit of one make: the output's value times what one make yields,
--- less the p05 cost of every reagent; and that over the cost, in basis
--- points. Nil unless every reagent is priced and the output is known - a
--- profit over part of a cost would overstate - and the percent needs a cost
--- above zero. Before the auction house's cut: the Crafting line's profit is
--- after it, and the addon does not know the tracker's cut.
---@param set AmdbReagentSet
---@return number|nil profit copper
---@return number|nil bp profit over the cost
local function profitOf(set)
    local sum, priced, count = total(set)
    local output = set.outputReference
    if output == nil or count == 0 or priced < count then
        return nil, nil
    end
    local makes = set.recipe.makes or 1
    local profit = makes * output - sum
    if sum <= 0 then
        return profit, nil
    end
    return profit, profit / sum * 10000
end

--- What one make yields, when the text should say: ` ×N` for more than one.
---@param set AmdbReagentSet
---@return string suffix
local function makesSuffix(set)
    local makes = set.recipe.makes
    return makes ~= nil and makes > 1 and (" ×" .. Format.count(makes)) or ""
end

--- The standard level's one line (SPEC 7.6): the sum, the profit where there
--- is one, then what the sum is.
---@param set AmdbReagentSet
---@return AmdbTipRow row
local function summaryRow(set)
    local sum, priced, count = total(set)
    local noun = count == 1 and "reagent" or "reagents"
    local parts = { priced < count and dim(priced .. " of " .. count .. " " .. noun) or dim(count .. " " .. noun) }
    if set.outputReference ~= nil then
        parts[#parts + 1] = dim("output " .. Format.money(set.outputReference) .. makesSuffix(set))
    end
    local text
    if priced == 0 then
        text = dim("unpriced") .. dim("  (") .. table.concat(parts, dim(" · ")) .. dim(")")
    else
        text = Format.money(sum)
        local profit, bp = profitOf(set)
        if profit ~= nil then
            text = text .. " -> " .. profitText(profit, bp)
        end
        text = text .. dim("  (p05 cost · ") .. table.concat(parts, dim(" · ")) .. dim(")")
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

--- The Shift block (SPEC 7.12.7): the total, one line per reagent, the profit
--- where there is one, and the output of a recipe item with its market value.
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
    local profit, bp = profitOf(set)
    if profit ~= nil then
        rows[#rows + 1] = { left = "Profit", right = profitText(profit, bp) }
    end
    local recipe = set.recipe
    if recipe.crafted ~= nil then
        local right = recipe.craftedName or tostring(recipe.crafted)
        right = right .. makesSuffix(set)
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
