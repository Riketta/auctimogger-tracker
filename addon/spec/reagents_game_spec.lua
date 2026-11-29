-- Specs for Adapters/reagents_game.lua (SPEC 7.12.6): the name resolver over
-- the client's item cache, and the client's `Use:` label.
--
-- `C_Item.GetItemInfoByID` is a fake with a name per id it holds and nil for
-- the rest, `C_Timer` a ticker the test ticks by hand, and `CreateFrame` an
-- event frame that records its registration and script. The stubs go into _G
-- with rawset: a spec file's own globals are private to it.

local Loader = require("spec.helpers.loader")

local STUBS = { "C_Item", "C_Timer", "CreateFrame", "USE_COLON", "issecretvalue" }

local A = Loader.load(
    Loader.namespace(),
    "Core/reagents/feed_names.lua",
    "Core/reagents/service.lua",
    "Adapters/reagents_game.lua"
)
local Game = A.ReagentsGame

---@type table<integer, string> the ids the fake client holds names for
local held = {}
---@type integer[] the ids asked of the fake client, in order
local asked = {}
---@type table the ticker the fake client handed out, with its ticks run by hand
local ticker

local function stubClient()
    held = { [2] = "Second Item", [3] = "second item", [10] = "Tenth" }
    asked = {}
    ticker = { ticks = 0, cancelled = 0, callback = nil }
    rawset(_G, "C_Item", {
        GetItemInfoByID = function(itemID)
            asked[#asked + 1] = itemID
            return held[itemID] ~= nil and { name = held[itemID] } or nil
        end,
    })
    rawset(_G, "C_Timer", {
        NewTicker = function(_, callback)
            ticker.callback = callback
            return ticker
        end,
    })
    ticker.Cancel = function(self)
        self.cancelled = self.cancelled + 1
    end
end

local frames = {}

local function stubFrame()
    frames = {}
    rawset(_G, "CreateFrame", function(kind)
        local frame = { kind = kind, events = {}, scripts = {} }
        function frame:RegisterEvent(event)
            self.events[#self.events + 1] = event
        end
        function frame:SetScript(script, handler)
            self.scripts[script] = handler
        end
        frames[#frames + 1] = frame
        return frame
    end)
end

--- A market whose records name items 1, 2 and 3, with 2 already named by the
--- feed: only 1 and 3 are queued for the client.
---@return table market
local function market()
    return {
        target = "alpha",
        raw = { items = { [1] = "packed", [2] = "packed" }, commodities = { [3] = "packed" } },
        names = { [2] = "Second Item" },
    }
end

--- Runs the warm-up to its end.
local function drain(_)
    for _ = 1, 10 do
        if ticker.callback == nil or ticker.cancelled > 0 then
            return
        end
        ticker.ticks = ticker.ticks + 1
        ticker.callback()
    end
end

describe("the client item index", function()
    local saved = {}

    before_each(function()
        for _, name in ipairs(STUBS) do
            saved[name] = rawget(_G, name)
        end
        stubClient()
        stubFrame()
        rawset(_G, "USE_COLON", "Use:")
        rawset(_G, "issecretvalue", nil)
    end)

    after_each(function()
        for _, name in ipairs(STUBS) do
            rawset(_G, name, saved[name])
        end
    end)

    it("registers into the namespace and returns its module", function()
        assert.is_table(Game)
        assert.equals("function", type(Game.newIndex))
        assert.equals("function", type(Game.useLabel))
    end)

    it("resolves nothing before the warm-up, then the names the client holds", function()
        local index = Game.newIndex({ store = {}, batch = 2, interval = 0.25 })
        assert.equals(0, index:size())
        assert.is_nil(index:resolve("Tenth Item", market()))
        assert.same({}, asked, "nothing is read until the ticker runs")
        assert.equals(1, #frames, "the event frame, created on the first warm-up")
        assert.same({ "GET_ITEM_INFO_RECEIVED" }, frames[1].events)
        assert.is_not_nil(ticker.callback)
        drain(index)
        -- Item 3's name is the client's ("second item"): indexed, not retried;
        -- item 1 is not held: one more pass, then the ticker stops.
        assert.same(
            { 1, 3, 1 },
            asked,
            "the unnamed exported items, a batch of two, then one more pass for the id the client does not hold"
        )
        assert.equals(1, ticker.cancelled, "then the ticker stops")
        assert.equals(1, index:size())
        assert.equals(3, index:resolve("second item", market()))
    end)

    it("indexes a name the client holds, the lowest id winning a shared one", function()
        held[1] = "First Item"
        local index = Game.newIndex({ store = {}, batch = 1 })
        index:resolve("Anything", market())
        drain(index)
        assert.same({ 1, 3 }, asked, "both ids are held: one pass, no retry")
        assert.equals(1, index:resolve("First Item", market()))
        -- The client's name for id 3, lower-cased and compared: the feed named id 2
        -- as Second Item, the index never read id 2.
        assert.equals(3, index:resolve("second item", market()), "case-insensitive")
        assert.equals(
            1,
            index:resolve("First Item", { raw = {}, names = {} }),
            "the index is the client's, not the market's"
        )
        assert.equals(2, index:size())
    end)

    it("indexes a name as it arrives with the event", function()
        local index = Game.newIndex({ store = {}, batch = 1 })
        index:resolve("Anything", market())
        local handler = frames[1].scripts.OnEvent
        held[1] = "Late Item"
        handler(frames[1], "GET_ITEM_INFO_RECEIVED", 1, true)
        assert.equals(1, index:resolve("Late Item", market()))
        handler(frames[1], "GET_ITEM_INFO_RECEIVED", 3, false)
        assert.is_nil(index:resolve("Third", market()), "a failure indexes nothing")
    end)

    it("queues a market once per session and never its feed-named items", function()
        local index = Game.newIndex({ store = {}, batch = 10 })
        local first = market()
        index:resolve("x", first)
        local warmUp = ticker.callback
        index:resolve("y", first)
        assert.equals(warmUp, ticker.callback, "one warm-up, one ticker")
        drain(index)
        assert.same({ 1, 3, 1 }, asked, "item 2 is named by the feed: never asked")
        index:resolve("z", first)
        assert.same({ 1, 3, 1 }, asked, "drained: nothing more is asked")
        index:resolve("w", { raw = { items = {} }, names = {} })
        assert.same({ 1, 3, 1 }, asked, "a market with nothing to queue starts nothing")
    end)

    it("resolves nothing and starts nothing on a client without C_Item or a timer", function()
        rawset(_G, "C_Item", nil)
        local index = Game.newIndex({ store = {} })
        assert.is_nil(index:resolve("Second", market()))
        assert.equals(0, #frames)
        assert.is_nil(ticker.callback)
        rawset(_G, "C_Item", {
            GetItemInfoByID = function()
                return { name = "X" }
            end,
        })
        rawset(_G, "C_Timer", nil)
        local index2 = Game.newIndex({ store = {} })
        index2:resolve("Second", market())
        assert.is_nil(ticker.callback, "no timer: no warm-up")
    end)

    it("chains with the feed's names through the service", function()
        local Service = A.Core.Reagents.Service
        local index = Game.newIndex({ store = {}, batch = 10 })
        local chain = Service.chain({ A.Core.Reagents.FeedNames.new(), index })
        local alpha = market()
        assert.equals(2, chain:resolve("Second Item", alpha), "the feed's name first")
        assert.is_nil(chain:resolve("Unknown Name", alpha))
        drain(index)
        assert.is_nil(chain:resolve("Unknown Name", alpha))
    end)

    it("reads the client's Use: label, and answers nil without one", function()
        assert.equals("Use:", Game.useLabel())
        rawset(_G, "USE_COLON", "Utiliser :")
        assert.equals("Utiliser :", Game.useLabel())
        rawset(_G, "USE_COLON", nil)
        assert.is_nil(Game.useLabel())
    end)
end)
