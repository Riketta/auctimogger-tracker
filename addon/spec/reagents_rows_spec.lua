-- Specs for Core/reagents/rows.lua (SPEC 7.12.7): the summary line and the
-- Shift block, line for line, with the profit over a fully priced recipe.
--
-- A set is built by hand, as the service would: the recipe, the prices per
-- item id and the output's reference.

local Loader = require("spec.helpers.loader")

local A = Loader.load(Loader.namespace(), "Core/format.lua", "Core/settings.lua", "Core/reagents/rows.lua")
local Rows = A.Core.Reagents.Rows
local Settings = A.Core.Settings

local DIM = "|cff666e80"
local BAD = "|cffff4040"
local RESET = "|r"

---@param copper integer
---@return string text the copper as plain money
local function money(copper)
    return A.Core.Format.money(copper)
end

---@param copper integer
---@return string text the copper as signed money
local function signed(copper)
    return A.Core.Format.moneySigned(copper)
end

--- A set of two reagents, one of them unpriced, with an output worth 250g.
---@return table set
local function set()
    return {
        recipe = {
            origin = "tooltip",
            crafted = 13852,
            craftedName = "Runecloth Shoulders",
            makes = 1,
            reagents = {
                { name = "Bolt of Runecloth", qty = 7, item = 14048 },
                { name = "Rune Thread", qty = 1, item = 14341 },
            },
        },
        prices = { [14048] = 100000 },
        outputReference = 2500000,
    }
end

--- The same, fully priced - 7 × 10g and 50c, 70g 50c in all - with an
--- output worth 100g: a profit of 29g 99s 50c, 43% of the cost.
---@return table set
local function priced()
    local full = set()
    full.prices[14341] = 50
    full.outputReference = 1000000
    return full
end

---@param shift boolean
---@return table context
local function context(shift)
    return { shift = shift, collapsed = false, settings = Settings.defaults() }
end

--- A row's text without its color codes.
---@param text string
---@return string plain
local function plain(text)
    return (text:gsub("|c%x%x%x%x%x%x%x%x", ""):gsub("|r", ""))
end

--- The text before the dim parenthetical: the cost, the arrow and the profit,
--- colors included.
---@param text string
---@return string head
local function head(text)
    local at = text:find(DIM, 1, true)
    return at ~= nil and text:sub(1, at - 1) or text
end

--- The parenthetical in plain: what the sum is.
---@param text string
---@return string tail
local function tail(text)
    local at = text:find(DIM, 1, true)
    return at ~= nil and plain(text:sub(at)) or ""
end

describe("Reagents rows", function()
    it("registers into the namespace and returns its module", function()
        assert.is_table(Rows)
        assert.equals("function", type(Rows.build))
    end)

    it("sums the priced reagents into one line at the standard level, saying what the sum is", function()
        local rows = Rows.build(set(), context(false))
        assert.equals(1, #rows)
        assert.equals("Reagents", rows[1].left)
        -- 7 × 10g; the unpriced reagent is counted, not added.
        assert.equals(
            money(700000) .. "  (p05 cost · 1 of 2 reagents · output " .. money(2500000) .. ")",
            plain(rows[1].right)
        )
    end)

    it("writes one reagent in the singular, and the output only when it is known", function()
        local single = set()
        single.recipe.reagents = { { name = "Rune Thread", qty = 1, item = 14341 } }
        single.prices = { [14341] = 50 }
        single.outputReference = nil
        local right = plain(Rows.build(single, context(false))[1].right)
        assert.equals(money(50) .. "  (p05 cost · 1 reagent)", right)
    end)

    it("says unpriced when nothing has a price", function()
        local unpriced = set()
        unpriced.prices = {}
        local right = plain(Rows.build(unpriced, context(false))[1].right)
        assert.equals("unpriced  (0 of 2 reagents · output " .. money(2500000) .. ")", right)
    end)

    it("follows the sum with the profit and its percent over the cost once every reagent is priced", function()
        local right = Rows.build(priced(), context(false))[1].right
        assert.equals(
            money(700050) .. " -> " .. signed(299950) .. "  +43%",
            head(right),
            "a gain plain, the Crafting line's manner"
        )
        assert.equals("  (p05 cost · 2 reagents · output " .. money(1000000) .. ")", tail(right))
    end)

    it("writes a loss in bad, amount and percent alike", function()
        local loss = priced()
        loss.outputReference = 500000
        local right = Rows.build(loss, context(false))[1].right
        assert.equals(
            money(700050) .. " -> " .. BAD .. signed(-200050) .. RESET .. "  " .. BAD .. "-29%" .. RESET,
            head(right)
        )
        assert.equals("  (p05 cost · 2 reagents · output " .. money(500000) .. ")", tail(right))
    end)

    it("leaves the percent out over a cost of zero, and the profit out over a part of the cost", function()
        local free = priced()
        free.prices = { [14048] = 0, [14341] = 0 }
        local right = Rows.build(free, context(false))[1].right
        assert.equals(money(0) .. " -> " .. signed(1000000), head(right), "no percent without a cost")
        -- The unpriced set: no arrow at all (the first test's text, unchanged).
        assert.is_nil(plain(Rows.build(set(), context(false))[1].right):find("→", 1, true))
    end)

    it("scales the output by what one make yields, and says so", function()
        local bulk = priced()
        bulk.recipe.makes = 5
        local right = Rows.build(bulk, context(false))[1].right
        -- 5 × 100g − 70g 50c = 429g 99s 50c, over 70g 50c: +614%.
        assert.equals(money(700050) .. " -> " .. signed(4299950) .. "  +614%", head(right))
        assert.equals("  (p05 cost · 2 reagents · output " .. money(1000000) .. " ×5)", tail(right))
    end)

    it("shows the full block under Shift: the total, a line per reagent, and the output", function()
        local rows = Rows.build(set(), context(true))
        assert.equals(4, #rows)
        assert.equals("Reagents (p05)", rows[1].left)
        assert.equals(money(700000), rows[1].right)
        assert.equals("  Bolt of Runecloth  ×7", rows[2].left)
        assert.equals(money(100000), rows[2].right)
        assert.equals("  Rune Thread", rows[3].left, "one unit: no multiplier")
        assert.equals(DIM .. "—" .. RESET, rows[3].right, "unpriced: a dim dash")
        assert.equals("Crafts", rows[4].left)
        assert.equals("Runecloth Shoulders" .. DIM .. "  " .. money(2500000) .. RESET, rows[4].right)
    end)

    it("gives the Shift block a Profit row over the reagent lines, before Crafts, once all is priced", function()
        local rows = Rows.build(priced(), context(true))
        assert.equals(5, #rows)
        assert.equals("  Rune Thread", rows[3].left)
        assert.equals(money(50), rows[3].right)
        assert.equals("Profit", rows[4].left)
        assert.equals(signed(299950) .. "  +43%", rows[4].right)
        assert.equals("Crafts", rows[5].left)
        assert.equals("Runecloth Shoulders" .. DIM .. "  " .. money(1000000) .. RESET, rows[5].right)
    end)

    it("shows a dim total under Shift when nothing is priced, and no Crafts line without a crafted item", function()
        local unpriced = set()
        unpriced.prices = {}
        unpriced.recipe.crafted = nil
        unpriced.recipe.craftedName = nil
        local rows = Rows.build(unpriced, context(true))
        assert.equals(3, #rows)
        assert.equals(DIM .. "—" .. RESET, rows[1].right)
        assert.is_nil(rows[4], "no profit, no crafts")
    end)

    it("names the crafted item by its id when the tooltip spelled none", function()
        local anonymous = set()
        anonymous.recipe.craftedName = nil
        local rows = Rows.build(anonymous, context(true))
        assert.equals("13852" .. DIM .. "  " .. money(2500000) .. RESET, rows[4].right)
    end)

    it("renders nothing for a collapsed owner or without a set", function()
        assert.is_nil(Rows.build(set(), { shift = false, collapsed = true, settings = Settings.defaults() }))
        assert.is_nil(Rows.build(nil, context(false)))
        assert.is_nil(Rows.build(set(), nil))
    end)
end)
