-- Specs for Core/crates/source.lua: the crate parser of SPEC 7.13.4.
--
-- The fixtures are the crate tooltips the owner captured in game on 2026-12-25
-- (Appendix A): the bundles sit in the Use: line's own text after newlines,
-- trailing spaces included; a third lays its rows out as separate lines, the
-- shape a client that wraps differently would produce. The resolver is a fake
-- that knows a few names.

local Loader = require("spec.helpers.loader")

local A = Loader.load(Loader.namespace(), "Core/crates/source.lua")
local Source = A.Core.Crates.Source

-- Waylaid Crate: Artisan Textiles (248698), as the client spelled it.
local TEXTILES = {
    "Waylaid Crate: Artisan Textiles ",
    "Use: Fill the crate with any bundle from the following list:\n- 40 Runecloth\n- 20 Thick Leather",
    "Requires Level 35 ",
    "ItemID 248698",
    "IconID 236994,132763",
    "SpellID 1247442",
    "ExpansionID 0",
    " Riketta Ultrix 1",
}

-- Waylaid Crate: Expert Ingots (248709), as the client spelled it.
local INGOTS = {
    "Waylaid Crate: Expert Ingots ",
    "Use: Fill the crate with any bundle from the following list:\n- 20 Mithril Bar\n- 15 Steel Bar\n- 10 Gold Bar ",
    "Requires Level 20 ",
    "ItemID 248709",
}

-- Waylaid Crate: Expert Parts (248710), its rows laid out one line each.
local PARTS = {
    "Waylaid Crate: Expert Parts",
    "Use: Fill the crate with any bundle from the following list:",
    "- 8 Iron Strut",
    "- 5 Iron Clasp",
    "- 2 Unstable Trigger",
    "- 5 Mithril Casing",
    "Requires Level 20",
}

--- A resolver that knows some names, case-insensitively, and records what it was asked.
---@param known table<string, integer>
---@return table resolver
---@return table asked
local function resolverOver(known)
    local asked = {}
    return {
        resolve = function(_, name)
            asked[#asked + 1] = name
            return known[name:lower()]
        end,
    },
        asked
end

local KNOWN = { ["runecloth"] = 14047, ["thick leather"] = 4234, ["mithril bar"] = 3860 }

---@param lines string[]|nil
---@return table query
local function query(lines)
    return { itemID = 248698, lines = lines }
end

local MARKET = { target = "test" }

describe("the crate source", function()
    it("registers into the namespace and returns its table", function()
        local namespace = Loader.namespace()
        local chunk = assert(loadfile(Loader.ROOT .. "/Core/crates/source.lua"))
        local module = chunk(Loader.ADDON, namespace)
        assert.equals(namespace.Core.Crates.Source, module)
    end)

    it("reads the bundles out of the Use: line's own text, trimmed, in order", function()
        local resolver, asked = resolverOver(KNOWN)
        local source = Source.new({ resolver = resolver })
        local crate = source:lookup(query(TEXTILES), MARKET)
        assert.is_table(crate)
        assert.same({
            { name = "Runecloth", qty = 40, item = 14047 },
            { name = "Thick Leather", qty = 20, item = 4234 },
        }, crate.bundles)
        assert.same({ "Runecloth", "Thick Leather" }, asked)
    end)

    it("stops at the first row that is not a bundle, however many rows there are", function()
        local source = Source.new({ resolver = resolverOver(KNOWN) })
        local crate = source:lookup(query(INGOTS), MARKET)
        assert.equals(3, #crate.bundles)
        assert.same(
            { "Mithril Bar", "Steel Bar", "Gold Bar" },
            { crate.bundles[1].name, crate.bundles[2].name, crate.bundles[3].name }
        )
        -- The trailing space of the last row is not part of the name.
        assert.equals("Gold Bar", crate.bundles[3].name)
        assert.equals(10, crate.bundles[3].qty)
        assert.is_nil(crate.bundles[3].item, "an unknown name keeps its name, unpriced")
    end)

    it("reads rows laid out one line each, after a Use: line of its own", function()
        local source = Source.new({ resolver = resolverOver(KNOWN) })
        local crate = source:lookup(query(PARTS), MARKET)
        assert.equals(4, #crate.bundles)
        assert.same({ "Iron Strut", "Iron Clasp", "Unstable Trigger", "Mithril Casing" }, {
            crate.bundles[1].name,
            crate.bundles[2].name,
            crate.bundles[3].name,
            crate.bundles[4].name,
        })
        assert.same(
            { 8, 5, 2, 5 },
            { crate.bundles[1].qty, crate.bundles[2].qty, crate.bundles[3].qty, crate.bundles[4].qty }
        )
    end)

    it("passes blank rows over, and ends the list at a row that is not a bundle", function()
        local source = Source.new({ resolver = resolverOver(KNOWN) })
        local crate =
            source:lookup(query({ "Use: Fill the crate", "", "  - 1 Runecloth  ", "- forty Thick Leather" }), MARKET)
        assert.same({ { name = "Runecloth", qty = 1, item = 14047 } }, crate.bundles)
    end)

    it("takes the first Use: line that has a bundle under it, and no other", function()
        local source = Source.new({ resolver = resolverOver(KNOWN) })
        local crate =
            source:lookup(query({ "Use: Teaches you how to sew.", "", "Use: Fill the crate", "- 2 Runecloth" }), MARKET)
        assert.equals(1, #crate.bundles)
        assert.equals("Runecloth", crate.bundles[1].name)
    end)

    it("answers nothing for a recipe's tooltip, a Use: line without bundle rows, or any other text", function()
        local source = Source.new({ resolver = resolverOver(KNOWN) })
        assert.is_nil(source:lookup(
            query({
                "Recipe: Swiftness Potion",
                "",
                "Swiftness Potion",
                "Use: Teaches you how to make a Swiftness Potion.",
                "Swiftthistle, Briarthorn, Empty Vial",
                "Requires Alchemy (60)",
            }),
            MARKET
        ))
        assert.is_nil(source:lookup(query({ "Use: Restores 50 health.", "Requires Level 5" }), MARKET))
        assert.is_nil(source:lookup(query({ "An Item", "Binds when picked up" }), MARKET))
    end)

    it("takes a count of zero, or a dash without a number, as no bundle", function()
        local source = Source.new({ resolver = resolverOver(KNOWN) })
        assert.is_nil(source:lookup(query({ "Use: Fill the crate", "- 0 Runecloth" }), MARKET))
        assert.is_nil(source:lookup(query({ "Use: Fill the crate", "- Runecloth" }), MARKET))
    end)

    it("answers nothing without lines, a market or a query", function()
        local source = Source.new({ resolver = resolverOver(KNOWN) })
        assert.is_nil(source:lookup(query(nil), MARKET))
        assert.is_nil(source:lookup(query({}), MARKET))
        assert.is_nil(source:lookup(query(TEXTILES), nil))
        assert.is_nil(source:lookup(nil, MARKET))
    end)

    it("reads the client's own Use: label, and the literal when it has none", function()
        local resolver = resolverOver(KNOWN)
        local literal = Source.new({ resolver = resolver })
        assert.equals("Use:", literal.useLabel)
        assert.is_table(literal:lookup(query(TEXTILES), MARKET))
        local labelled = Source.new({ resolver = resolver, useLabel = "Utiliser :" })
        assert.is_table(labelled:lookup(query({ "Utiliser : Remplissez la caisse\n- 40 Runecloth" }), MARKET))
        assert.is_nil(labelled:lookup(query(TEXTILES), MARKET), "the English label is not this client's")
        assert.equals("Use:", Source.new({ resolver = resolver, useLabel = "" }).useLabel)
    end)
end)
