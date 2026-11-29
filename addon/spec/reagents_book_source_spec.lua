-- Specs for Core/reagents/book_source.lua (SPEC 7.12.5): the reagent source
-- over the feed's `recipes` section, as the store parses it.
--
-- A market here is the least the source reads: the store's `recipes` and
-- `names` tables.

local Loader = require("spec.helpers.loader")

local A = Loader.load(Loader.namespace(), "Core/reagents/book_source.lua")
local BookSource = A.Core.Reagents.BookSource

local MARKET = {
    names = { [1] = "One", [2] = "Two" },
    recipes = {
        [1] = { makes = 3, reagents = { { item = 2, qty = 4 }, { item = 9, qty = 1 } } },
        [7] = { makes = 1, reagents = { { item = 1, qty = 1 } } },
    },
}

describe("BookSource", function()
    it("registers into the namespace and returns its module", function()
        assert.is_table(BookSource)
        assert.equals("function", type(BookSource.new))
        assert.equals("book", BookSource.new().name)
    end)

    it("answers the recipe the book holds for the item, with exact ids", function()
        local source = BookSource.new()
        local recipe = source:lookup({ itemID = 1, lines = nil }, MARKET)
        assert.is_not_nil(recipe)
        assert.equals("book", recipe.origin)
        assert.equals(1, recipe.crafted)
        assert.equals("One", recipe.craftedName)
        assert.equals(3, recipe.makes)
        assert.same({ { name = "Two", qty = 4, item = 2 }, { name = "9", qty = 1, item = 9 } }, recipe.reagents)
    end)

    it("answers nothing for an item the book does not craft, or without a market", function()
        local source = BookSource.new()
        assert.is_nil(source:lookup({ itemID = 2 }, MARKET))
        assert.is_nil(source:lookup({ itemID = 1 }, nil))
        assert.is_nil(source:lookup({ itemID = nil }, MARKET))
        assert.is_nil(source:lookup(nil, MARKET))
        assert.is_nil(source:lookup({ itemID = 1 }, { target = "alpha" }))
    end)

    it("answers for an output the market does not export: the line is keyed by the item", function()
        local source = BookSource.new()
        local recipe = source:lookup({ itemID = 7 }, { names = {}, recipes = MARKET.recipes })
        assert.equals(7, recipe.crafted)
        assert.equals("7", recipe.craftedName, "no name in the section: the id stands in")
        assert.equals(1, recipe.makes)
    end)

    it("does not read the tooltip lines: the book is exact on its own", function()
        local source = BookSource.new()
        local recipe = source:lookup({ itemID = 1, lines = { "Use: Teaches you how to sew nonsense." } }, MARKET)
        assert.equals(2, #recipe.reagents)
    end)
end)
