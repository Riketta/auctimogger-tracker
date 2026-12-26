-- Specs for Core/reagents/service.lua (SPEC 7.12.3): the sources in order
-- behind their switches, the prices and the output reference, the rows at the
-- context's level, and the resolver chain.
--
-- Sources, prices and records are recording fakes: the service is the
-- orchestrator, and what it asks of whom is the subject.

local Loader = require("spec.helpers.loader")

local A = Loader.load(
    Loader.namespace(),
    "Core/format.lua",
    "Core/settings.lua",
    "Core/feed_names.lua",
    "Core/reagents/rows.lua",
    "Core/reagents/service.lua"
)
local Reagents = A.Core.Reagents.Service
local Settings = A.Core.Settings

--- A recording source. `answer` is the recipe it answers, `false` to answer
--- nothing (a book without the item), nil to raise.
---@param name string
---@param answer any the recipe it answers, false for nothing, nil to raise
---@param switch boolean|nil false: switched off; nil: always on
---@return table source entry
local function source(name, answer, switch)
    local entry = { source = { name = name, calls = 0 } }
    entry.source.lookup = function(self, _, _)
        self.calls = self.calls + 1
        if answer == nil then
            error(name .. " raised")
        end
        if answer == false then
            return nil
        end
        return answer
    end
    if switch ~= nil then
        entry.enabled = function()
            return switch
        end
    end
    return entry
end

local BOOK = {
    origin = "book",
    crafted = 1,
    craftedName = "One",
    makes = 1,
    reagents = { { name = "Two", qty = 2, item = 2 } },
}
local TOOLTIP = {
    origin = "tooltip",
    crafted = 5,
    craftedName = "Five",
    makes = 1,
    reagents = { { name = "Mystery", qty = 1, item = nil }, { name = "Two", qty = 3, item = 2 } },
}

---@param sources table[]
---@param price integer|nil what the prices port answers
---@param reference integer|nil what the record answers
---@return table reagents
---@return table log what was asked: `latest`, `records`, `said`
local function build(sources, price, reference)
    local log = { latest = 0, records = 0, said = {} }
    local reagents = Reagents.new({
        sources = sources,
        prices = {
            latest = function(_, itemID, _)
                log.latest = log.latest + 1
                log.lastItem = itemID
                return price
            end,
        },
        recordOf = function(itemID)
            log.records = log.records + 1
            log.lastCrafted = itemID
            if reference == nil then
                return nil
            end
            return {
                reference = function()
                    return reference
                end,
            }
        end,
        say = function(text, level)
            log.said[#log.said + 1] = { text, level }
        end,
    })
    return reagents, log
end

local MARKET = { target = "alpha" }

describe("Reagents service", function()
    it("registers into the namespace and returns its module", function()
        assert.is_table(Reagents)
        assert.equals("function", type(Reagents.new))
        assert.equals("function", type(Reagents.chain))
    end)

    it("asks the sources in order and keeps the first answer: the book before the parser", function()
        local book = source("book", BOOK)
        local tooltip = source("tooltip", TOOLTIP)
        local reagents, log = build({ book, tooltip }, 100, 900)
        local set = reagents:resolve(1, { "Use: x" }, MARKET)
        assert.equals(1, book.source.calls)
        assert.equals(0, tooltip.source.calls, "the book answered first")
        assert.equals("book", set.recipe.origin)
        assert.same({ [2] = 100 }, set.prices)
        assert.equals(900, set.outputReference)
        assert.equals(2, log.lastItem)
        assert.equals(1, log.lastCrafted)
    end)

    it("moves on to the next source when the first answers nothing", function()
        local book = source("book", false)
        local tooltip = source("tooltip", TOOLTIP)
        local reagents, log = build({ book, tooltip }, 100, nil)
        local set = reagents:resolve(5, { "Use: x" }, MARKET)
        assert.equals(1, book.source.calls)
        assert.equals(1, tooltip.source.calls)
        assert.equals("tooltip", set.recipe.origin)
        -- Only the priced reagent is asked for; the output without a record has no reference.
        assert.equals(1, log.latest)
        assert.is_nil(set.outputReference)
    end)

    it("skips a switched-off source and reads the switch at every lookup", function()
        local tooltip = source("tooltip", TOOLTIP)
        local on = false
        tooltip.enabled = function()
            return on
        end
        local reagents = build({ tooltip }, nil, nil)
        assert.is_nil(reagents:resolve(5, { "Use: x" }, MARKET))
        assert.equals(0, tooltip.source.calls)
        on = true
        assert.is_not_nil(reagents:resolve(5, { "Use: x" }, MARKET))
        assert.equals(1, tooltip.source.calls)
    end)

    it("skips a source that raises for that call, reports it once, and asks it again next time", function()
        local raising = source("raising", nil)
        local book = source("book", BOOK)
        local reagents, log = build({ raising, book }, nil, nil)
        local first = reagents:resolve(1, {}, MARKET)
        assert.equals("book", first.recipe.origin, "the next source answered")
        local second = reagents:resolve(1, {}, MARKET)
        assert.equals("book", second.recipe.origin)
        assert.equals(2, raising.source.calls, "a heuristic that failed once is asked again")
        assert.equals(1, #log.said, "reported once")
        assert.is_true(log.said[1][1]:find("reagent source raising raised", 1, true) ~= nil)
        assert.equals("bad", log.said[1][2])
    end)

    it("answers nothing for a battle pet or without a market, asking nobody", function()
        local book = source("book", BOOK)
        local reagents = build({ book }, nil, nil)
        assert.is_nil(reagents:resolve(nil, {}, MARKET))
        assert.is_nil(reagents:resolve(1, {}, nil))
        assert.equals(0, book.source.calls)
    end)

    it("reads a switch that raises as off, and a source answering junk as nothing", function()
        local odd = source("odd", "not a recipe")
        odd.enabled = function()
            error("switch raised")
        end
        local book = source("book", BOOK)
        local reagents = build({ odd, book }, nil, nil)
        assert.equals("book", reagents:resolve(1, {}, MARKET).recipe.origin)
        assert.equals(0, odd.source.calls)
        odd.enabled = nil
        -- A string answer is not a recipe: the next source is asked.
        assert.equals("book", reagents:resolve(1, {}, MARKET).recipe.origin)
        assert.equals(1, odd.source.calls)
    end)

    it("renders rows at the context's level, and nothing while the line is off", function()
        local reagents = build({ source("book", BOOK) }, 100, nil)
        local set = reagents:resolve(1, {}, MARKET)
        local settings = Settings.defaults()
        local standard = reagents:rows(set, { shift = false, collapsed = false, settings = settings })
        assert.equals(1, #standard)
        assert.equals("Reagents", standard[1].left)
        local detail = reagents:rows(set, { shift = true, collapsed = false, settings = settings })
        assert.equals(3, #detail)
        Settings.setLine(settings, "reagents", false)
        assert.is_nil(reagents:rows(set, { shift = true, collapsed = false, settings = settings }))
        assert.is_nil(reagents:rows(nil, { shift = true, collapsed = false, settings = settings }))
    end)

    it("chains resolvers: the first id wins, and nothing when none answers", function()
        local first = {
            resolve = function(_, name)
                return name == "Known" and 25 or nil
            end,
        }
        local second = {
            resolve = function(_, name)
                return name == "Known" and 117 or (name == "Other" and 9 or nil)
            end,
        }
        local chain = Reagents.chain({ first, second })
        assert.equals(25, chain:resolve("Known", MARKET))
        assert.equals(9, chain:resolve("Other", MARKET))
        assert.is_nil(chain:resolve("None", MARKET))
        assert.is_nil(Reagents.chain({}):resolve("Known", MARKET))
    end)
end)
