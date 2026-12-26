-- Specs for Core/crates/rows.lua: the crate rows of SPEC 7.13.5 - the one
-- line of the standard level with the cheapest bundle and its cost, the
-- block under Shift with every bundle, the cheapest in good and named again;
-- nothing for a collapsed owner.

local Loader = require("spec.helpers.loader")

local A = Loader.load(
    Loader.namespace(),
    "Core/format.lua",
    "Core/settings.lua",
    "Core/crates/source.lua",
    "Core/crates/rows.lua"
)
local Rows = A.Core.Crates.Rows
local Format = A.Core.Format

---@param text string
---@return string plain
local function plain(text)
    return (text:gsub("|c%x%x%x%x%x%x%x%x", ""):gsub("|r", ""))
end

---@param copper integer
---@return string text
local function money(copper)
    return Format.money(copper)
end

--- A set of three bundles - 40 of item 1, 20 of item 2, 10 of item 3 - priced
--- as given; an absent price leaves its bundle unpriced.
---@param prices table<integer, integer>|nil
---@return table set
local function set(prices)
    return {
        crate = {
            bundles = {
                { name = "Runecloth", qty = 40, item = 1 },
                { name = "Thick Leather", qty = 20, item = 2 },
                { name = "Gold Bar", qty = 10, item = 3 },
            },
        },
        prices = prices or {},
    }
end

---@param shift boolean
---@return table context
local function context(shift)
    return { shift = shift, collapsed = false, settings = A.Core.Settings.defaults() }
end

-- Prices chosen so the order of the rows is not the order of cost: the
-- middle bundle is the cheapest.
local PRICED = set({ [1] = 700000, [2] = 312500, [3] = 1500000 })

describe("the crate rows", function()
    it("registers into the namespace and returns its table", function()
        local namespace = Loader.namespace()
        local chunk = assert(loadfile(Loader.ROOT .. "/Core/crates/rows.lua"))
        local module = chunk(Loader.ADDON, namespace)
        assert.equals(namespace.Core.Crates.Rows, module)
    end)

    it("gives the standard level one line: the cheapest bundle's cost, then what it is, in dim", function()
        local rows = Rows.build(PRICED, context(false))
        assert.equals(1, #rows)
        assert.equals("Crate", rows[1].left)
        -- 20 × 31g 25s.
        assert.equals(money(6250000) .. "  (20 Thick Leather · cheapest of 3 · p05)", plain(rows[1].right))
        -- Everything after the cost is dim, the cost itself plain.
        assert.equals(money(6250000), rows[1].right:sub(1, #money(6250000)))
        assert.equals("|cff666e80  (", rows[1].right:sub(#money(6250000) + 1, #money(6250000) + 13))
    end)

    it("counts the unpriced bundles beside the cheapest, and only priced ones can be it", function()
        -- Runecloth at 70g a unit and Gold Bar at 150g: 2800g against 1500g.
        local rows = Rows.build(set({ [1] = 700000, [3] = 1500000 }), context(false))
        assert.equals(money(15000000) .. "  (10 Gold Bar · cheapest of 2 · 1 unpriced · p05)", plain(rows[1].right))
    end)

    it("says unpriced when no bundle has a price, all of it dim", function()
        local rows = Rows.build(set(), context(false))
        assert.equals("unpriced  (3 bundles · p05)", plain(rows[1].right))
        -- Six parts, each opened in dim: nothing of the line is plain.
        assert.equals(6, select(2, rows[1].right:gsub("|cff666e80", "")))
    end)

    it("keeps a tie to the first bundle", function()
        -- 40 × 1g against 20 × 2g.
        local rows = Rows.build(set({ [1] = 1000, [2] = 2000 }), context(false))
        assert.equals(money(40000) .. "  (40 Runecloth · cheapest of 2 · 1 unpriced · p05)", plain(rows[1].right))
    end)

    it("gives the Shift block: the header with the cheapest, one line per bundle, the cheapest named again", function()
        local rows = Rows.build(PRICED, context(true))
        assert.equals(5, #rows)
        assert.equals("Crate bundles (p05)", rows[1].left)
        assert.equals("cheapest  " .. money(6250000), plain(rows[1].right))
        assert.equals("  40 Runecloth", rows[2].left)
        assert.equals(money(700000) .. "  ×40  " .. money(28000000), plain(rows[2].right))
        assert.equals("  20 Thick Leather", rows[3].left)
        assert.equals(money(312500) .. "  ×20  " .. money(6250000), plain(rows[3].right))
        assert.equals("  10 Gold Bar", rows[4].left)
        assert.equals(money(1500000) .. "  ×10  " .. money(15000000), plain(rows[4].right))
        assert.equals("Cheapest", rows[5].left)
        assert.equals("20 Thick Leather  " .. money(6250000), plain(rows[5].right))
    end)

    it("draws the cheapest bundle's cost in good, and nothing else in good", function()
        local rows = Rows.build(PRICED, context(true))
        local good = "|cff3dc773"
        assert.is_not_nil(rows[3].right:find(good .. money(6250000), 1, true), "the cheapest's cost")
        assert.is_nil(rows[2].right:find(good, 1, true))
        assert.is_nil(rows[4].right:find(good, 1, true))
        assert.is_not_nil(rows[1].right:find(good .. "cheapest", 1, true), "the header's word")
    end)

    it("shows an unpriced bundle as a dash, and the Cheapest line goes to a priced one", function()
        local rows = Rows.build(set({ [1] = 700000 }), context(true))
        assert.equals(5, #rows)
        assert.equals(money(700000) .. "  ×40  " .. money(28000000), plain(rows[2].right))
        assert.equals("—", plain(rows[3].right))
        assert.equals("—", plain(rows[4].right))
        assert.equals("40 Runecloth  " .. money(28000000), plain(rows[5].right))
    end)

    it("gives the Shift block no Cheapest line when nothing is priced", function()
        local rows = Rows.build(set(), context(true))
        assert.equals(4, #rows)
        assert.equals("unpriced", plain(rows[1].right))
        for index = 2, 4 do
            assert.equals("—", plain(rows[index].right))
        end
    end)

    it("renders nothing for a collapsed owner, or without a set", function()
        local collapsed = context(true)
        collapsed.collapsed = true
        assert.is_nil(Rows.build(PRICED, collapsed))
        assert.is_nil(Rows.build(nil, context(false)))
    end)
end)
