-- Specs for Core/reagents/feed_names.lua (SPEC 7.12.6): the name resolver
-- over the feed's `names` section.
--
-- A market here is the least the resolver reads: a `names` table.

local Loader = require("spec.helpers.loader")

local A = Loader.load(Loader.namespace(), "Core/reagents/feed_names.lua")
local FeedNames = A.Core.Reagents.FeedNames

local MARKET = {
    names = {
        [25] = "Vanish",
        [117] = "vanish",
        [2589] = "Linen Cloth",
    },
}

describe("FeedNames", function()
    it("registers into the namespace and returns its module", function()
        assert.is_table(FeedNames)
        assert.equals("function", type(FeedNames.new))
    end)

    it("resolves a name to its item id, case-insensitively", function()
        local resolver = FeedNames.new()
        assert.equals(2589, resolver:resolve("Linen Cloth", MARKET))
        assert.equals(2589, resolver:resolve("linen cloth", MARKET))
        assert.equals(2589, resolver:resolve("LINEN CLOTH", MARKET))
    end)

    it("answers the lowest id when several items share one name", function()
        local resolver = FeedNames.new()
        assert.equals(25, resolver:resolve("Vanish", MARKET))
        assert.equals(25, resolver:resolve("vanish", MARKET))
    end)

    it("answers nil for an unknown name, a non-string, or no market", function()
        local resolver = FeedNames.new()
        assert.is_nil(resolver:resolve("Rune Thread", MARKET))
        assert.is_nil(resolver:resolve(nil, MARKET))
        assert.is_nil(resolver:resolve(42, MARKET))
        assert.is_nil(resolver:resolve("Vanish", nil))
        assert.is_nil(resolver:resolve("Vanish", { target = "alpha" }))
    end)

    it("counts the names of a market, and nothing for one without the section", function()
        local resolver = FeedNames.new()
        assert.equals(3, resolver:size(MARKET))
        assert.equals(0, resolver:size({}))
        assert.equals(0, resolver:size(nil))
    end)

    it("builds the index once per market: a later name is not picked up", function()
        local resolver = FeedNames.new()
        assert.is_nil(resolver:resolve("Rune Thread", MARKET))
        MARKET.names[14341] = "Rune Thread"
        assert.is_nil(resolver:resolve("Rune Thread", MARKET), "the index was built on the first ask")
        MARKET.names[14341] = nil
        -- A fresh resolver sees the market as it is now.
        assert.equals(25, FeedNames.new():resolve("Vanish", MARKET))
    end)
end)
