local _, A = ...
A.Core = A.Core or {}
A.Core.Crates = A.Core.Crates or {}

-- Core/crates/source.lua - the crate parser (pure Lua, SPEC 7.13.4).
--
-- A Waylaid Crate's tooltip names its bundles in its `Use:` line: `Use: Fill
-- the crate with any bundle from the following list:`, and one row a bundle
-- after it, `- <qty> <name>` (Appendix A) - on the client seen, the rows are
-- in that one font string after newlines, and the right column is empty. The
-- trigger is structural, nothing keyed on "crate" or "bundle": a `Use:` line
-- followed by rows of that shape, in the line's own text first and then in
-- the lines after it, for a client that lays them out separately. The first
-- row that is neither blank nor `- <qty> <name>` ends the list - `Requires
-- Level 20`, in every crate seen. A recipe's `Use:` line names its reagents
-- another way, so a recipe resolves nothing here and a crate nothing in the
-- recipe parser. Names resolve through the resolver; an unresolved one keeps
-- its name and shows no price. Nothing here reads a game global or a clock.

---@class AmdbCrateBundle
---@field name string the item's name as the tooltip spells it, trimmed
---@field qty integer how many the crate takes, at least 1
---@field item integer|nil the resolved id; nil: unpriced

---@class AmdbCrate
---@field bundles AmdbCrateBundle[] in the tooltip's order, at least one

---@class AmdbCrateQuery
---@field itemID integer|nil
---@field lines string[]|nil the owner tooltip's left column, blank lines included; nil when unknown

---@class AmdbCrateNameResolver
---@field resolve fun(self: AmdbCrateNameResolver, name: string, market: AmdbMarket|nil): integer|nil

---@class AmdbCrateSourceDeps
---@field resolver AmdbCrateNameResolver
---@field useLabel string|nil the client's `Use:` label; "Use:" when absent

--- The parser, as the crates service's source.
---@class AmdbCrateSource
---@field name string "crate"
---@field resolver AmdbCrateNameResolver
---@field useLabel string
local CrateSource = {}
CrateSource.__index = CrateSource

---@class AmdbCratesSourceModule
---@field new fun(deps: AmdbCrateSourceDeps): AmdbCrateSource
local Module = {}
A.Core.Crates.Source = Module

local DEFAULT_LABEL = "Use:"

--- The rows of one tooltip line: its text split on newlines, each trimmed.
---@param text string
---@return string[] rows
local function rowsOf(text)
    local rows = {}
    for row in (text .. "\n"):gmatch("(.-)\n") do
        rows[#rows + 1] = row:match("^%s*(.-)%s*$") or ""
    end
    return rows
end

--- A bundle row, `- <qty> <name>`: how many, and of what; nil for any other
--- row. A count of zero is no bundle.
---@param row string
---@return integer|nil qty
---@return string|nil name
local function bundleOf(row)
    local digits, name = row:match("^%s*%-%s*(%d+)%s+(.-)%s*$")
    local qty = tonumber(digits)
    if qty == nil or qty < 1 or name == nil or name == "" then
        return nil, nil
    end
    return qty, name
end

--- Whether `line` is a `Use:` line.
---@param line any
---@param label string
---@return boolean use
local function isUse(line, label)
    return type(line) == "string" and line:sub(1, #label) == label
end

--- The bundles after the `Use:` line at `index`: the rest of that line's
--- text first, then the lines after it, each a bundle row; blank rows are
--- passed over, any other row ends the list. Each name resolves as it is
--- read, so an unresolved one keeps its name.
---@param lines string[]
---@param index integer
---@param label string
---@param resolver AmdbCrateNameResolver
---@param market AmdbMarket|nil
---@return AmdbCrateBundle[] bundles
local function bundlesAfter(lines, index, label, resolver, market)
    local bundles = {}
    ---@param row string trimmed
    ---@return boolean more whether the list goes on
    local function take(row)
        if row ~= "" then
            local qty, name = bundleOf(row)
            if qty == nil or name == nil then
                return false
            end
            bundles[#bundles + 1] = { name = name, qty = qty, item = resolver:resolve(name, market) }
        end
        return true
    end
    local own = rowsOf(lines[index]:sub(#label + 1))
    -- The first row is the Use: text itself.
    for position = 2, #own do
        if not take(own[position]) then
            return bundles
        end
    end
    for position = index + 1, #lines do
        local line = lines[position]
        local row = type(line) == "string" and (line:match("^%s*(.-)%s*$") or "") or ""
        if not take(row) then
            return bundles
        end
    end
    return bundles
end

---@param deps AmdbCrateSourceDeps
---@return AmdbCrateSource source
function Module.new(deps)
    local label = deps.useLabel
    if type(label) ~= "string" or label == "" then
        label = DEFAULT_LABEL
    end
    return setmetatable({ name = "crate", resolver = deps.resolver, useLabel = label }, CrateSource)
end

--- The crate an item is, or nil: no lines, no market, or no `Use:` line
--- followed by bundle rows. The first `Use:` line with a bundle under it wins.
---@param query AmdbCrateQuery|nil
---@param market AmdbMarket|nil
---@return AmdbCrate|nil crate
function CrateSource:lookup(query, market)
    if type(query) ~= "table" or market == nil then
        return nil
    end
    local lines = query.lines
    if type(lines) ~= "table" then
        return nil
    end
    for index = 1, #lines do
        if isUse(lines[index], self.useLabel) then
            local bundles = bundlesAfter(lines, index, self.useLabel, self.resolver, market)
            if #bundles > 0 then
                return { bundles = bundles }
            end
        end
    end
    return nil
end

return Module
