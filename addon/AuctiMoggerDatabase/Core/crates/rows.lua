local _, A = ...
A.Core = A.Core or {}
A.Core.Crates = A.Core.Crates or {}

-- Core/crates/rows.lua - the crate rows (pure Lua, SPEC 7.13.5).
--
-- One priced crate becomes the rows of a section frame: at the standard level
-- one line, the cheapest bundle and what it costs; under Shift every bundle
-- with its unit price, its quantity and its cost, the cheapest in good and
-- named again below. A bundle costs `qty × latest p05` - the sniping floor, as
-- the reagent rows price theirs, never a crafting cost - and only a priced
-- bundle can be the cheapest: one the market never priced is not for sale. A
-- filled crate binds to the player, so there is no profit to count. Nothing
-- here reads a game global or a clock.

---@type AmdbFormatModule
local Format = A.Core.Format

---@class AmdbCratesRowsModule
---@field build fun(set: AmdbCrateSet, context: AmdbTipContext): AmdbTipRow[]|nil
local Rows = {}
A.Core.Crates.Rows = Rows

---@param text string
---@return string dim
local function dim(text)
    return Format.colorize("dim", text)
end

---@param text string
---@return string good
local function good(text)
    return Format.colorize("good", text)
end

--- What a bundle costs, `qty × p05`; nil when its item is unpriced.
---@param bundle AmdbCrateBundle
---@param prices table<integer, integer>
---@return integer|nil cost
local function costOf(bundle, prices)
    local item = bundle.item
    local unit = item ~= nil and prices[item] or nil
    if unit == nil then
        return nil
    end
    return bundle.qty * unit
end

--- The cheapest of the priced bundles - the first on a tie - its cost, how
--- many bundles are priced and how many there are.
---@param set AmdbCrateSet
---@return AmdbCrateBundle|nil bundle
---@return integer|nil cost
---@return integer priced
---@return integer count
local function cheapest(set)
    local best, bestCost, priced = nil, nil, 0
    local bundles = set.crate.bundles
    for index = 1, #bundles do
        local cost = costOf(bundles[index], set.prices)
        if cost ~= nil then
            priced = priced + 1
            if bestCost == nil or cost < bestCost then
                best, bestCost = bundles[index], cost
            end
        end
    end
    return best, bestCost, priced, #bundles
end

--- `40 Runecloth`: the bundle as the tooltip spells it.
---@param bundle AmdbCrateBundle
---@return string label
local function labelOf(bundle)
    return Format.count(bundle.qty) .. " " .. bundle.name
end

--- The standard level's one line: the cheapest bundle's cost, then in dim
--- what it is, among how many priced, over p05.
---@param set AmdbCrateSet
---@return AmdbTipRow row
local function summaryRow(set)
    local best, cost, priced, count = cheapest(set)
    local noun = count == 1 and "bundle" or "bundles"
    if best == nil or cost == nil then
        local parts = { dim(count .. " " .. noun), dim("p05") }
        return { left = "Crate", right = dim("unpriced") .. dim("  (") .. table.concat(parts, dim(" · ")) .. dim(")") }
    end
    local parts = { dim(labelOf(best)), dim("cheapest of " .. priced) }
    if priced < count then
        parts[#parts + 1] = dim((count - priced) .. " unpriced")
    end
    parts[#parts + 1] = dim("p05")
    return { left = "Crate", right = Format.money(cost) .. dim("  (") .. table.concat(parts, dim(" · ")) .. dim(")") }
end

--- The Shift block (SPEC 7.13.5): the header with the cheapest and its cost,
--- one line per bundle - unit price, `×qty`, cost, the cheapest's cost in
--- good - and the cheapest named again.
---@param set AmdbCrateSet
---@return AmdbTipRow[] rows
local function detailRows(set)
    local best, cost = cheapest(set)
    local head
    if best ~= nil and cost ~= nil then
        head = good("cheapest") .. "  " .. Format.money(cost)
    else
        head = dim("unpriced")
    end
    local rows = { { left = "Crate bundles (p05)", right = head } }
    local bundles = set.crate.bundles
    for index = 1, #bundles do
        local bundle = bundles[index]
        local item = bundle.item
        local unit = item ~= nil and set.prices[item] or nil
        local right
        if unit == nil then
            right = dim("—")
        elseif bundle == best then
            right = Format.money(unit)
                .. dim("  ×" .. Format.count(bundle.qty))
                .. "  "
                .. good(Format.money(unit * bundle.qty) or "")
        else
            right = Format.money(unit)
                .. dim("  ×" .. Format.count(bundle.qty))
                .. "  "
                .. Format.money(unit * bundle.qty)
        end
        rows[#rows + 1] = { left = "  " .. labelOf(bundle), right = right }
    end
    if best ~= nil and cost ~= nil then
        rows[#rows + 1] = { left = "Cheapest", right = labelOf(best) .. "  " .. Format.money(cost) }
    end
    return rows
end

--- The rows of one set at the context's level: the summary line at the
--- standard level, the block under Shift, nothing for a collapsed owner. The
--- `crates` line key is read by the service, as `reagents` is.
---@param set AmdbCrateSet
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
