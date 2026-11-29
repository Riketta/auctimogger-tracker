-- Specs for Core/reagents/tooltip_source.lua (SPEC 7.12.4): the parser over
-- the recipe tooltip's own text.
--
-- The fixture is the Forever client's own dump of `Pattern: Runecloth
-- Shoulders` (SPEC, Appendix A): thirteen lines, the `Use:` trigger at 11 and
-- the reagent line at 12. Names resolve through the real FeedNames over a
-- names table, so the merge of a split name is exercised end to end.

local Loader = require("spec.helpers.loader")

local A = Loader.load(Loader.namespace(), "Core/reagents/feed_names.lua", "Core/reagents/tooltip_source.lua")
local FeedNames = A.Core.Reagents.FeedNames
local TooltipSource = A.Core.Reagents.TooltipSource

local NAMES = {
    [13852] = "Runecloth Shoulders",
    [14047] = "Runecloth",
    [14048] = "Bolt of Runecloth",
    [14051] = "Ironweb Spider Silk",
    [14052] = "Rugged Leather",
    [14341] = "Rune Thread",
    [14055] = "Spider, Ironweb Silk",
    [2450] = "Swiftness Potion",
    [2452] = "Swiftthistle",
    [2453] = "Briarthorn",
    [2428] = "Empty Vial",
}

---@type table a market reduced to its names
local MARKET = { names = NAMES }

-- The dump, as the adapter hands it over: the left column, blank lines kept.
local DUMP = {
    "Pattern: Runecloth Shoulders",
    "",
    "Runecloth Shoulders",
    "Binds when equipped",
    "Shoulder",
    "59 Armor",
    "+15 Intellect",
    "Equip: Increases damage and healing done by magical spells and effects by up to 12.",
    "Requires Level 56",
    "You haven't collected this appearance",
    "Use: Teaches you how to sew Runecloth Shoulders.",
    "Bolt of Runecloth (7), Ironweb Spider Silk (2), Rugged Leather (4), Rune Thread",
    "Requires Tailoring (260)",
}

-- The second in-game fixture (SPEC, Appendix A): a potion, whose crafted item
-- carries a `Use:` line of its own above the recipe's. The first `Use:` taken,
-- the reagent line read as `Requires Level 5`, the block never showed.
local POTION = {
    "Recipe: Swiftness Potion",
    "",
    "Swiftness Potion",
    "Use: Increases run speed by 50% for 15 sec.",
    "Requires Level 5",
    "Use: Teaches you how to make a Swiftness Potion.",
    "Swiftthistle, Briarthorn, Empty Vial",
    "Requires Alchemy (60)",
}

---@param lines string[]|nil
---@param useLabel string|nil
---@param market table|nil the market; MARKET when absent
---@return AmdbRecipe|nil recipe
local function lookup(lines, useLabel, market)
    local source = TooltipSource.new({ resolver = FeedNames.new(), useLabel = useLabel })
    return source:lookup({ itemID = 14504, lines = lines }, market or MARKET)
end

--- `lookup`, insisting on a recipe: for the tests that read its fields.
---@param lines string[]|nil
---@param useLabel string|nil
---@param market table|nil
---@return AmdbRecipe recipe
local function must(lines, useLabel, market)
    local recipe = lookup(lines, useLabel, market)
    assert.is_not_nil(recipe, "the tooltip spells a recipe")
    ---@type AmdbRecipe
    return recipe
end

describe("TooltipSource", function()
    it("registers into the namespace and returns its module", function()
        assert.is_table(TooltipSource)
        assert.equals("function", type(TooltipSource.new))
        assert.equals("tooltip", TooltipSource.new({ resolver = FeedNames.new() }).name)
    end)

    it("reads the dump: the reagents with their quantities, and the crafted item", function()
        local recipe = must(DUMP)
        assert.is_not_nil(recipe)
        assert.equals("tooltip", recipe.origin)
        assert.equals(13852, recipe.crafted, "the line after the blank one")
        assert.equals("Runecloth Shoulders", recipe.craftedName)
        assert.equals(1, recipe.makes, "the text does not say")
        assert.same({
            { name = "Bolt of Runecloth", qty = 7, item = 14048 },
            { name = "Ironweb Spider Silk", qty = 2, item = 14051 },
            { name = "Rugged Leather", qty = 4, item = 14052 },
            { name = "Rune Thread", qty = 1, item = 14341 },
        }, recipe.reagents)
    end)

    it("resolves names case-insensitively", function()
        local recipe = must({
            "Recipe: Bolt of Runecloth",
            "",
            "Bolt of Runecloth",
            "Use: Teaches you how to tailor Bolt of Runecloth.",
            "bolt of runecloth (1)",
        })
        assert.same({ { name = "bolt of runecloth", qty = 1, item = 14048 } }, recipe.reagents)
    end)

    it("answers nothing without a Use: line", function()
        assert.is_nil(lookup({ "An Item", "", "Some Item", "Requires Level 5" }))
        assert.is_nil(lookup({}))
        assert.is_nil(lookup(nil))
    end)

    it("answers nothing when the line after Use: carries no reagents", function()
        -- A summon toy has a Use: line too.
        assert.is_nil(lookup({ "Toy", "", "A Pet", "Use: Teaches you how to summon a pet." }))
        assert.is_nil(lookup({ "Recipe: Bolt of Runecloth", "Use: Teaches you how to tailor Bolt of Runecloth." }))
    end)

    it("mends a name with a comma inside by merging the pieces", function()
        local recipe = must({
            "Recipe: Spider Silk",
            "",
            "Spider Silk",
            "Use: Teaches you how to tailor Spider, Ironweb Silk.",
            "Spider, Ironweb Silk (2)",
        })
        assert.same({ { name = "Spider, Ironweb Silk", qty = 2, item = 14055 } }, recipe.reagents)
    end)

    it("keeps an unresolved piece unpriced and gives the next its own turn", function()
        local recipe = must({
            "Recipe: Bolt of Runecloth",
            "",
            "Bolt of Runecloth",
            "Use: Teaches you how to tailor Bolt of Runecloth.",
            "Mystery Dust, Bolt of Runecloth (7), Rune Thread",
        })
        assert.same({
            { name = "Mystery Dust", qty = 1, item = nil },
            { name = "Bolt of Runecloth", qty = 7, item = 14048 },
            { name = "Rune Thread", qty = 1, item = 14341 },
        }, recipe.reagents)
    end)

    it("answers nothing when no piece resolves: a line after Use: is not yet a recipe", function()
        assert.is_nil(lookup({
            "Pattern: Runecloth Shoulders",
            "",
            "Runecloth Shoulders",
            "Use: Teaches you how to sew Runecloth Shoulders.",
            "Requires Tailoring (260)",
        }))
    end)

    it("reads the potion: the recipe's Use: line is the second, under the crafted item's own", function()
        local recipe = must(POTION)
        assert.equals(2450, recipe.crafted, "the line after the blank one")
        assert.equals("Swiftness Potion", recipe.craftedName)
        assert.same({
            { name = "Swiftthistle", qty = 1, item = 2452 },
            { name = "Briarthorn", qty = 1, item = 2453 },
            { name = "Empty Vial", qty = 1, item = 2428 },
        }, recipe.reagents)
    end)

    it("anchors on the skill requirement under the reagent line, names resolving or not", function()
        -- The layout stands on its own: a feed without names still shows the
        -- reagents by name, unpriced.
        local recipe = must(POTION, nil, { names = {} })
        assert.same({
            { name = "Swiftthistle", qty = 1, item = nil },
            { name = "Briarthorn", qty = 1, item = nil },
            { name = "Empty Vial", qty = 1, item = nil },
        }, recipe.reagents)
        assert.is_nil(recipe.crafted)
        assert.is_nil(recipe.craftedName)
    end)

    it("the layout wins over a crafted item's Use: whose next line happens to resolve", function()
        local recipe = must({
            "Recipe: Bolt of Runecloth",
            "",
            "Bolt of Runecloth",
            "Use: Wraps you in Bolt of Runecloth.",
            "Bolt of Runecloth",
            "Requires Level 5",
            "Use: Teaches you how to tailor Bolt of Runecloth.",
            "Rune Thread",
            "Requires Tailoring (60)",
        })
        assert.same({ { name = "Rune Thread", qty = 1, item = 14341 } }, recipe.reagents)
    end)

    it("a recipe without a reagent line: the requirement under the trigger is no reagent line", function()
        assert.is_nil(lookup({
            "Recipe: Bolt of Runecloth",
            "",
            "Bolt of Runecloth",
            "Use: Teaches you how to tailor Bolt of Runecloth.",
            "Requires Tailoring (260)",
            "Sell Price: 40",
        }))
    end)

    it("passes over every Use: line whose next line names nothing", function()
        -- The crafted item's Use: over a requirement line, and a recipe whose
        -- reagent line resolves nothing: no recipe.
        assert.is_nil(lookup({
            "Recipe: Mystery",
            "",
            "Mystery",
            "Use: Does something.",
            "Requires Level 5",
            "Use: Teaches you how to make Mystery.",
            "Mystery Dust",
        }))
        -- The crafted item's Use: is tried first and takes nothing from the
        -- recipe's own line: a quantity suffix on a requirement is not a reagent.
        local recipe = must({
            "Recipe: Bolt of Runecloth",
            "",
            "Bolt of Runecloth",
            "Use: Wraps you in cloth.",
            "Requires Tailoring (260)",
            "Use: Teaches you how to tailor Bolt of Runecloth.",
            "Bolt of Runecloth (1)",
        })
        assert.same({ { name = "Bolt of Runecloth", qty = 1, item = 14048 } }, recipe.reagents)
    end)

    it(
        "falls back to the trigger's suffix for the crafted item when the line after the blank resolves to nothing",
        function()
            local recipe = must({
                "Recipe: Bolt of Runecloth",
                "Use: Teaches you how to tailor Bolt of Runecloth.",
                "Runecloth (4)",
            })
            assert.equals(14048, recipe.crafted)
            assert.equals("Bolt of Runecloth", recipe.craftedName)
        end
    )

    it("leaves the crafted item unknown when neither spells it", function()
        local recipe =
            must({ "Something", "", "Nothing Known", "Use: Teaches you how to sew Whatever This Is.", "Rune Thread" })
        assert.is_nil(recipe.crafted)
        assert.is_nil(recipe.craftedName)
        assert.equals(1, #recipe.reagents)
    end)

    it("matches the Use: label the adapter hands over, or the English one", function()
        assert.is_not_nil(
            lookup(
                { "Recette", "", "Bolt of Runecloth", "Utiliser : Apprend à coudre Bolt of Runecloth.", "Rune Thread" },
                "Utiliser :"
            )
        )
        assert.is_nil(lookup({
            "Recette",
            "",
            "Bolt of Runecloth",
            "Utiliser : Apprend à coudre Bolt of Runecloth.",
            "Rune Thread",
        }))
        assert.is_not_nil(
            lookup(
                { "Recipe: Bolt of Runecloth", "Use: Teaches you how to tailor Bolt of Runecloth.", "Rune Thread" },
                nil
            )
        )
    end)

    it("answers nothing without a market", function()
        local source = TooltipSource.new({ resolver = FeedNames.new() })
        assert.is_nil(source:lookup({ itemID = 1, lines = DUMP }, nil))
        assert.is_nil(source:lookup(nil, MARKET))
    end)
end)
