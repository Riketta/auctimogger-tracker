-- Specs for the crates as the tooltip's second contributor (SPEC 7.13, 7.5.2):
-- the real reagents and crates services over the golden carrier, registered in
-- that order; a crate tooltip resolves nothing in the recipe parser and a
-- recipe tooltip nothing in the crate parser; both answer for one item, each
-- in a section frame of its own, in the order of priority; a third contributor
-- is more than the column holds, and the last is left out and reported.
--
-- The scaffolding is tooltip_reagents_spec's: the real store, decoder, row
-- builder, column and attached frames run together over the golden carrier,
-- and the frames are recording stubs handed out one per CreateFrame.

local Loader = require("spec.helpers.loader")

local FILES = {
    "Core/pack.lua",
    "Core/record.lua",
    "Core/market.lua",
    "Core/settings.lua",
    "Core/format.lua",
    "Core/resolve.lua",
    "Core/tooltip_lines.lua",
    "Core/anchor.lua",
    "Core/feed_names.lua",
    "Core/reagents/rows.lua",
    "Core/reagents/book_source.lua",
    "Core/reagents/tooltip_source.lua",
    "Core/reagents/service.lua",
    "Core/crates/source.lua",
    "Core/crates/rows.lua",
    "Core/crates/service.lua",
    "Adapters/market_files.lua",
    "Adapters/extra_tip.lua",
    "Adapters/tip_column.lua",
    "Adapters/tooltip.lua",
}

local NOW = 1795560000
local GOLDEN = Loader.FIXTURES .. "/database_v4.lua"

-- Item 25 of the golden carrier, Vanish: a record, and the book's recipe.
local LINK = "|cff1eff00|Hitem:25::::::::120:::::|h[Vanish]|h|r"

local TITLE = "|cffff7d0aAuctiMogger Database|r"

-- A crate whose bundles the carrier names and prices: two Hardened Stone
-- (117), or forty Vanish (25).
local CRATE_LINES = {
    "Waylaid Crate: Test Parts",
    "Use: Fill the crate with any bundle from the following list:\n- 2 Hardened Stone\n- 40 Vanish",
    "Requires Level 20",
}

-- The recipe tooltip of Appendix A, for an item the carrier has no record of.
local RECIPE_LINES = {
    "Recipe: Swiftness Potion",
    "",
    "Swiftness Potion",
    "Use: Teaches you how to make a Swiftness Potion.",
    "Hardened Stone",
    "Requires Alchemy (60)",
}

--- An owner tooltip that records its hooks.
---@return table owner
local function newOwner()
    local owner = { link = LINK, shown = false, collapsed = false, hooks = {} }
    function owner:HookScript(script, handler)
        self.hooks[script] = handler
    end
    function owner:GetItem()
        return "Vanish", self.link
    end
    function owner:IsTooltipCollapsed()
        return self.collapsed
    end
    function owner:GetLeft()
        return 400
    end
    function owner:GetRight()
        return 600
    end
    function owner:GetEffectiveScale()
        return 1
    end
    return owner
end

--- The attached frame, recording what is rendered into it.
---@return table frame
local function newFrame()
    local frame = { lines = {}, points = {}, shown = false }
    function frame:NumLines()
        return #self.lines
    end
    function frame:SetOwner(owner)
        self.owner = owner
    end
    function frame:ClearLines()
        self.lines = {}
    end
    function frame:ClearAllPoints()
        self.points = {}
    end
    function frame:SetPoint(...)
        self.points[#self.points + 1] = { ... }
    end
    function frame:AddLine(text)
        self.lines[#self.lines + 1] = { text }
    end
    function frame:AddDoubleLine(left, right)
        self.lines[#self.lines + 1] = { left, right }
    end
    function frame:Show()
        self.shown = true
    end
    function frame:Hide()
        self.shown = false
    end
    function frame:GetWidth()
        return 200
    end
    function frame:GetEffectiveScale()
        return 1
    end
    function frame:GetName()
        return self.name
    end
    return setmetatable(frame, {
        __index = function()
            return function() end
        end,
    })
end

--- A color code stripped.
---@param text string
---@return string plain
local function plain(text)
    return (text:gsub("|c%x%x%x%x%x%x%x%x", ""):gsub("|r", ""))
end

--- The left-hand texts of `lines`.
---@param lines table
---@return string[] texts
local function lefts(lines)
    local out = {}
    for index = 1, #lines do
        out[index] = lines[index][1]
    end
    return out
end

--- The right-hand text of the one line whose label is `left`, in a frame.
---@param frame table
---@param left string
---@return string|nil right
local function rightOf(frame, left)
    for index = 1, #frame.lines do
        if frame.lines[index][1] == left then
            return frame.lines[index][2]
        end
    end
    return nil
end

--- A recording contributor answering a fixed set and one fixed row.
---@param label string
---@return table contributor
local function contributorOver(label)
    return {
        resolve = function()
            return { label = label }
        end,
        rows = function()
            return { { left = label, right = "row" } }
        end,
    }
end

--- The tooltip's left column as the processor hands it.
---@param lines string[]
---@return table payload
local function payload(lines)
    local out = {}
    for index = 1, #lines do
        out[index] = { leftText = lines[index] }
    end
    return out
end

describe("the crates as a contributor", function()
    local saved = {}
    local STUBS = {
        "CreateFrame",
        "UIParent",
        "GameTooltip",
        "ItemRefTooltip",
        "C_TooltipInfo",
        "IsShiftKeyDown",
        "IsControlKeyDown",
        "issecretvalue",
    }
    local A
    local frames
    local gameTooltip
    local said
    local shift

    --- The tooltip over contributors, in order.
    ---@param contributors table
    ---@return table tooltip
    local function tooltipOver(contributors)
        local tooltip = A.Tooltip.new({
            store = A.store,
            settings = A.Core.Settings.defaults(),
            say = function(text, level)
                said[#said + 1] = { text, level }
            end,
            contributors = contributors,
        })
        return tooltip
    end

    --- The real services over the carrier, sharing the feed's names.
    ---@return table reagents
    ---@return table crates
    local function services()
        local R, C = A.Core.Reagents, A.Core.Crates
        local market = A.store:primary()
        local chain = A.Core.FeedNames.chain({ A.Core.FeedNames.new() })
        local prices = {
            latest = function(_, itemID, wanted)
                local record = wanted:record(itemID)
                if record == nil then
                    return nil
                end
                for _, name in ipairs({ "d1", "d7", "d14", "d30" }) do
                    local block = record.spans[name]
                    if block ~= nil then
                        return block.p05
                    end
                end
                return nil
            end,
        }
        local reagents = R.Service.new({
            sources = {
                { source = R.BookSource.new() },
                { source = R.TooltipSource.new({ resolver = chain }) },
            },
            prices = prices,
            recordOf = function(itemID)
                return market:record(itemID)
            end,
        })
        local crates = C.Service.new({ source = C.Source.new({ resolver = chain }), prices = prices })
        return reagents, crates
    end

    --- Hovers an item with lines, the way the game does.
    ---@param tooltip table
    ---@param id integer
    ---@param lines table|nil
    local function hover(tooltip, id, lines)
        tooltip:onTooltip(gameTooltip, { id = id, type = "item", lines = lines ~= nil and payload(lines) or nil })
    end

    before_each(function()
        for _, name in ipairs(STUBS) do
            saved[name] = rawget(_G, name)
        end
        said = {}
        shift = false
        frames = {}
        rawset(_G, "CreateFrame", function(_, name)
            local made = newFrame()
            made.name = name
            frames[#frames + 1] = made
            return made
        end)
        rawset(_G, "UIParent", {
            GetRight = function()
                return 1920
            end,
            GetEffectiveScale = function()
                return 1
            end,
        })
        rawset(_G, "IsShiftKeyDown", function()
            return shift
        end)
        rawset(_G, "IsControlKeyDown", function()
            return false
        end)
        rawset(_G, "issecretvalue", nil)
        rawset(_G, "C_TooltipInfo", nil)
        gameTooltip = newOwner()
        rawset(_G, "GameTooltip", gameTooltip)
        rawset(_G, "ItemRefTooltip", newOwner())

        A = Loader.load(Loader.namespace(), unpack(FILES))
        A.clock = function()
            return NOW
        end
        Loader.carrier(A, GOLDEN)
    end)

    after_each(function()
        for _, name in ipairs(STUBS) do
            rawset(_G, name, saved[name])
        end
    end)

    it("shows a crate's cheapest bundle alone under the header, for an item the market has no record of", function()
        local reagents, crates = services()
        local tooltip = tooltipOver({ reagents, crates })
        hover(tooltip, 248698, CRATE_LINES)
        assert.is_nil(A.store:primary():record(248698))
        assert.is_true(frames[1].shown)
        assert.equals(1, #frames, "no section frame: the crate stands alone")
        assert.same({ TITLE, "Crate" }, lefts(frames[1].lines))
        local right = plain(rightOf(frames[1], "Crate") or "")
        assert.is_true(right:find("cheapest of 2", 1, true) ~= nil, right)
        -- Both bundles are priced; the cheaper is named, at its cost.
        local market = A.store:primary()
        local function p05(id)
            local record = market:record(id)
            for _, name in ipairs({ "d1", "d7", "d14", "d30" }) do
                if record.spans[name] ~= nil then
                    return record.spans[name].p05
                end
            end
            return nil
        end
        local stone, vanish = 2 * p05(117), 40 * p05(25)
        local cheapest = math.min(stone, vanish)
        assert.equals(A.Core.Format.money(cheapest), right:sub(1, #A.Core.Format.money(cheapest)))
        assert.is_nil(rightOf(frames[1], "Reagents"), "a crate resolves nothing in the recipe parser")
        assert.same({}, said)
    end)

    it("shows a recipe's reagents and no crate, for a recipe tooltip", function()
        local reagents, crates = services()
        hover(tooltipOver({ reagents, crates }), 2450, RECIPE_LINES)
        assert.equals(1, #frames)
        assert.same({ TITLE, "Reagents" }, lefts(frames[1].lines))
        assert.is_nil(rightOf(frames[1], "Crate"), "a recipe resolves nothing in the crate parser")
    end)

    it("gives an item both answer a section each, in the order of priority", function()
        local reagents, crates = services()
        local tooltip = tooltipOver({ reagents, crates })
        hover(tooltip, 25, CRATE_LINES)
        assert.equals(3, #frames, "the primary and two sections")
        assert.is_nil(rightOf(frames[1], "Reagents"))
        assert.is_nil(rightOf(frames[1], "Crate"))
        assert.equals("Reagents", frames[2].lines[1][1])
        assert.equals("Crate", frames[3].lines[1][1])
        -- The stack: the first section under the primary, the second under it.
        assert.same({ { "TOPLEFT", frames[1], "BOTTOMLEFT", 0, -4 } }, frames[2].points)
        assert.same({ { "TOPLEFT", frames[2], "BOTTOMLEFT", 0, -4 } }, frames[3].points)
        shift = true
        tooltip:onModifier("LSHIFT")
        assert.equals("Crate bundles (p05)", frames[3].lines[1][1])
        assert.equals(4, #frames[3].lines, "the header, two bundles, the cheapest")
        assert.equals("Reagents (p05)", frames[2].lines[1][1])
    end)

    it("leaves the crate section out when the crates line is off", function()
        local reagents, crates = services()
        local tooltip = tooltipOver({ reagents, crates })
        assert.is_true(A.Core.Settings.setLine(tooltip.settings, "crates", false))
        hover(tooltip, 25, CRATE_LINES)
        assert.equals(2, #frames, "the primary and the reagents alone")
        assert.equals("Reagents", frames[2].lines[1][1])
    end)

    it("leaves a third contributor out, reported once, when the column holds two sections", function()
        local tooltip = tooltipOver({ contributorOver("One"), contributorOver("Two"), contributorOver("Three") })
        hover(tooltip, 25, nil)
        assert.equals(3, #frames, "the primary and two sections")
        assert.equals("One", frames[2].lines[1][1])
        assert.equals("Two", frames[3].lines[1][1])
        assert.same({
            { "tooltip error (reported once): 3 sections where the column holds 2: the last are left out", "bad" },
        }, said)
        hover(tooltip, 25, nil)
        assert.equals(1, #said, "reported once")
    end)

    it("detaches a contributor that raises and goes on with the other", function()
        local raising = {
            resolve = function()
                error("crates broke", 0)
            end,
            rows = function()
                return {}
            end,
        }
        local tooltip = tooltipOver({ contributorOver("Reagents"), raising })
        hover(tooltip, 25, nil)
        assert.equals(2, #frames)
        assert.equals("Reagents", frames[2].lines[1][1])
        assert.same({ { "tooltip error (reported once): crates broke", "bad" } }, said)
        assert.is_false(tooltip.contributors[2], "detached")
    end)
end)
