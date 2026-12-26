-- Specs for Core/crates/service.lua: the crates contributor of SPEC 7.13.3 -
-- asked once for a crate with every resolvable bundle priced, then for rows
-- at the context's level, behind the `crates` line key.

local Loader = require("spec.helpers.loader")

local A = Loader.load(
    Loader.namespace(),
    "Core/settings.lua",
    "Core/format.lua",
    "Core/crates/source.lua",
    "Core/crates/rows.lua",
    "Core/crates/service.lua"
)
local Service = A.Core.Crates.Service
local Settings = A.Core.Settings

local MARKET = { target = "test" }

--- A source over a fixed crate, recording its lookups.
---@param crate table|nil
---@return table source
---@return table calls
local function sourceOver(crate)
    local calls = {}
    return {
        name = "fake",
        lookup = function(_, query, market)
            calls[#calls + 1] = { query, market }
            return crate
        end,
    },
        calls
end

local CRATE = {
    bundles = {
        { name = "Runecloth", qty = 40, item = 1 },
        { name = "Thick Leather", qty = 20, item = 2 },
        { name = "Gold Bar", qty = 10, item = nil },
    },
}

--- A prices port over a fixed table, recording its reads.
---@param prices table<integer, integer>
---@return table port
---@return integer[] asked
local function pricesOver(prices)
    local asked = {}
    return {
        latest = function(_, itemID)
            asked[#asked + 1] = itemID
            return prices[itemID]
        end,
    },
        asked
end

---@param shift boolean
---@return table context
local function context(shift)
    return { shift = shift, collapsed = false, settings = Settings.defaults() }
end

describe("the crates service", function()
    it("registers into the namespace and returns its table", function()
        local namespace = Loader.namespace()
        local chunk = assert(loadfile(Loader.ROOT .. "/Core/crates/service.lua"))
        local module = chunk(Loader.ADDON, namespace)
        assert.equals(namespace.Core.Crates.Service, module)
    end)

    it("asks the source once, with the item and the lines, and prices every resolved bundle once", function()
        local source, calls = sourceOver(CRATE)
        local prices, asked = pricesOver({ [1] = 700000 })
        local crates = Service.new({ source = source, prices = prices })
        local lines = { "Use: Fill the crate", "- 40 Runecloth" }
        local set = crates:resolve(248698, lines, MARKET)
        assert.equals(1, #calls)
        assert.equals(248698, calls[1][1].itemID)
        assert.equals(lines, calls[1][1].lines)
        assert.equals(MARKET, calls[1][2])
        assert.same(CRATE, set.crate)
        assert.same({ 1, 2 }, asked)
        assert.same({ [1] = 700000 }, set.prices)
    end)

    it("answers nothing for a battle pet, without a market, or when the source answers nothing", function()
        local source = sourceOver(CRATE)
        local prices = pricesOver({})
        local crates = Service.new({ source = source, prices = prices })
        assert.is_nil(crates:resolve(nil, {}, MARKET))
        assert.is_nil(crates:resolve(248698, {}, nil))
        local silent = Service.new({ source = sourceOver(nil), prices = prices })
        assert.is_nil(silent:resolve(248698, {}, MARKET))
    end)

    it("gives the rows at the context's level, and none with the crates line off or without a set", function()
        local crates = Service.new({ source = sourceOver(CRATE), prices = pricesOver({ [1] = 700000, [2] = 312500 }) })
        local set = crates:resolve(248698, {}, MARKET)
        local standard = crates:rows(set, context(false))
        assert.equals(1, #standard)
        assert.equals("Crate", standard[1].left)
        local detail = crates:rows(set, context(true))
        assert.equals(5, #detail)
        assert.equals("Crate bundles (p05)", detail[1].left)
        local settings = Settings.defaults()
        assert.is_true(Settings.setLine(settings, "crates", false))
        assert.is_nil(crates:rows(set, { shift = true, collapsed = false, settings = settings }))
        assert.is_nil(crates:rows(nil, context(true)))
    end)
end)
