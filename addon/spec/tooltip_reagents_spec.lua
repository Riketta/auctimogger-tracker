-- Specs for the reagents subsystem as the tooltip's optional contributor
-- (SPEC 7.12.3 and 7.5.2): asked once at the hook with the payload's lines,
-- its answer kept for the Shift rebuild and the Ctrl release, its rows in a
-- section frame of their own under the primary, a raising contributor
-- reported once and detached.
--
-- The real store, decoder, row builder and attached frame run together over
-- the golden carrier, as in tooltip_spec.lua; the contributors are recording
-- fakes, and one test runs the real service.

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
    "Core/reagents/rows.lua",
    "Core/feed_names.lua",
    "Core/reagents/book_source.lua",
    "Core/reagents/tooltip_source.lua",
    "Core/reagents/service.lua",
    "Adapters/market_files.lua",
    "Adapters/extra_tip.lua",
    "Adapters/tip_column.lua",
    "Adapters/tooltip.lua",
}

local NOW = 1795560000
local GOLDEN = Loader.FIXTURES .. "/database_v4.lua"

-- Item 25 of the golden carrier: the fixture's recipe, two Hardened Stone
-- (117) a make, named Vanish.
local LINK = "|cff1eff00|Hitem:25::::::::120:::::|h[An Item]|h|r"

local DIM = "|cff666e80"
local MUTED = "|cff99a1b3"
local RESET = "|r"
local TITLE = "|cffff7d0aAuctiMogger Database|r"
local TARGET = "forever-eu-pvp-alliance"
local FOOTER_25 = DIM .. "25 · item · feed v4" .. RESET

local REAGENT_ROW = { left = "Reagents", right = "p05 cost" }

--- An owner tooltip that records its hooks (as tooltip_spec.lua's).
---@param link any what GetItem answers as the link
---@return table owner
local function newOwner(link)
    local owner = { link = link, shown = false, collapsed = false, hooks = {} }
    function owner:HookScript(script, handler)
        self.hooks[script] = handler
    end
    function owner:IsShown()
        return self.shown
    end
    function owner:GetItem()
        return "An Item", self.link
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
    function frame:SetOwner(owner, anchor)
        self.owner = owner
        self.anchor = anchor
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
        return "AuctiMoggerDatabaseTip"
    end
    return setmetatable(frame, {
        __index = function()
            return function() end
        end,
    })
end

--- A recording contributor over a fixed set, or one that raises.
---@param raising boolean|nil
---@return table contributor
---@return table calls
local function newContributor(raising)
    local calls = { resolve = {}, rows = {} }
    local set = {
        recipe = {
            origin = "tooltip",
            crafted = 13852,
            craftedName = "Runecloth Shoulders",
            makes = 1,
            reagents = { { name = "Rune Thread", qty = 1, item = 14341 } },
        },
        prices = {},
        outputReference = nil,
    }
    return {
        resolve = function(_, itemID, lines, market)
            calls.resolve[#calls.resolve + 1] = { itemID, lines, market }
            if raising then
                error("resolve failed", 0)
            end
            return set
        end,
        rows = function(_, kept, context)
            calls.rows[#calls.rows + 1] = { kept, context.shift }
            if raising then
                error("rows failed", 0)
            end
            return { REAGENT_ROW }
        end,
    },
        calls
end

--- A color code stripped: the row texts compare in plain.
---@param text string
---@return string plain
local function plain(text)
    return (text:gsub("|c%x%x%x%x%x%x%x%x", ""):gsub("|r", ""))
end

describe("the reagents contributor", function()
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
    local frame
    local frames
    local gameTooltip
    local itemRef
    local said
    local shift
    local ctrl

    --- Hovers an item the way the game does: the hook, then the owner's show.
    ---@param tooltip table
    ---@param id integer|nil
    local function hover(tooltip, id)
        gameTooltip.shown = false
        tooltip:onTooltip(gameTooltip, { id = id or 25, type = "item" })
        gameTooltip.shown = true
    end

    --- The index of the rendered line equal to `row`, or nil.
    ---@param row table
    ---@return integer|nil index
    local function lineWith(row)
        for index = 1, #frame.lines do
            if frame.lines[index][1] == row.left and frame.lines[index][2] == row.right then
                return index
            end
        end
        return nil
    end

    --- The right-hand text of the one line whose label is `left`.
    ---@param left string
    ---@return string|nil right
    local function rightOf(left)
        for index = 1, #frame.lines do
            if frame.lines[index][1] == left then
                return frame.lines[index][2]
            end
        end
        return nil
    end

    before_each(function()
        for _, name in ipairs(STUBS) do
            saved[name] = rawget(_G, name)
        end
        said = {}
        shift = false
        ctrl = false
        frames = {}
        rawset(_G, "CreateFrame", function()
            local made = newFrame()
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
            return ctrl
        end)
        rawset(_G, "issecretvalue", nil)
        rawset(_G, "C_TooltipInfo", nil)
        gameTooltip = newOwner(LINK)
        itemRef = newOwner(LINK)
        rawset(_G, "GameTooltip", gameTooltip)
        rawset(_G, "ItemRefTooltip", itemRef)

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

    --- The tooltip over a contributor.
    ---@param contributor table|nil
    ---@return table tooltip
    local function tooltipOver(contributor)
        local tooltip = A.Tooltip.new({
            store = A.store,
            settings = A.Core.Settings.defaults(),
            say = function(text, level)
                said[#said + 1] = { text, level }
            end,
            contributor = nil,
            contributors = { contributor },
        })
        -- The column's primary frame: the first CreateFrame handed out.
        frame = frames[1]
        return tooltip
    end

    --- The section frame, under the primary: created when a section first shows.
    ---@return table section
    local function section()
        return frames[2]
    end

    --- The right-hand text of the section frame's one line whose label is `left`.
    ---@param left string
    ---@return string|nil right
    local function sectionRightOf(left)
        for index = 1, #section().lines do
            if section().lines[index][1] == left then
                return section().lines[index][2]
            end
        end
        return nil
    end

    it(
        "is asked once at the hook, with the payload's left column, and its rows fill a frame of their own under the primary",
        function()
            local contributor, calls = newContributor()
            local tooltip = tooltipOver(contributor)
            tooltip:onTooltip(gameTooltip, {
                id = 25,
                type = "item",
                lines = {
                    { leftText = "An Item" },
                    { leftText = "" },
                    { leftText = "Use: Teaches you how to sew." },
                    { rightText = "x" },
                },
            })
            assert.equals(1, #calls.resolve)
            assert.equals(25, calls.resolve[1][1])
            assert.same({ "An Item", "", "Use: Teaches you how to sew.", "" }, calls.resolve[1][2])
            assert.equals(A.store:primary(), calls.resolve[1][3])
            assert.equals(1, #calls.rows)
            -- The primary keeps the builder's own rows, the sparkline last; the
            -- contributor's row is the section frame's, stacked under the primary.
            assert.equals("30 days", frame.lines[#frame.lines][1])
            assert.is_nil(lineWith(REAGENT_ROW))
            assert.same({ { "Reagents", "p05 cost" } }, section().lines)
            assert.same({ { "TOPLEFT", frame, "BOTTOMLEFT", 0, -4 } }, section().points)
        end
    )

    it("renders the kept set again under Shift without asking twice, in the section frame", function()
        local contributor, calls = newContributor()
        local tooltip = tooltipOver(contributor)
        hover(tooltip)
        assert.equals(1, #calls.resolve)
        shift = true
        tooltip:onModifier("LSHIFT")
        assert.equals(1, #calls.resolve, "the lines are not re-read")
        assert.equals(2, #calls.rows)
        assert.is_true(calls.rows[2][2], "built for the detail level")
        assert.equals(calls.rows[1][1], calls.rows[2][1], "the same set")
        assert.same({ { "Reagents", "p05 cost" } }, section().lines)
        assert.equals(FOOTER_25, frame.lines[#frame.lines][1], "the primary's footer stays the primary's")
    end)

    it("renders the kept set again when Ctrl is released without asking twice", function()
        local contributor, calls = newContributor()
        local tooltip = tooltipOver(contributor)
        hover(tooltip)
        assert.equals(1, #calls.resolve)
        ctrl = true
        tooltip:onModifier("LCTRL")
        assert.is_false(frame.shown)
        assert.is_false(section().shown, "the column goes down as one")
        ctrl = false
        tooltip:onModifier("LCTRL")
        assert.is_true(frame.shown)
        assert.is_true(section().shown)
        assert.equals(1, #calls.resolve, "the lines are not re-read")
        assert.equals(2, #calls.rows)
        assert.equals(calls.rows[1][1], calls.rows[2][1], "the same set")
        assert.same({ { "Reagents", "p05 cost" } }, section().lines)
    end)

    it("gives a collapsed owner none of the rows", function()
        local tooltip = tooltipOver(newContributor())
        gameTooltip.collapsed = true
        hover(tooltip)
        assert.equals(1, #frames, "no section frame")
        assert.equals(4, #frame.lines, "the header and the three basics")
    end)

    it("reads the lines through C_TooltipInfo on the script path, where the client has it", function()
        rawset(_G, "C_TooltipInfo", {
            GetHyperlink = function()
                return { lines = { { leftText = "From the client" }, { leftText = nil } } }
            end,
        })
        local contributor, calls = newContributor()
        tooltipOver(contributor):onTooltip(itemRef, nil)
        assert.same({ "From the client", "" }, calls.resolve[1][2])
        rawset(_G, "C_TooltipInfo", nil)
        local other, otherCalls = newContributor()
        tooltipOver(other):onTooltip(itemRef, nil)
        assert.is_nil(otherCalls.resolve[1][2], "no C_TooltipInfo: no lines")
    end)

    it("reports a contributor that raised once, and goes on without it", function()
        local tooltip = tooltipOver(newContributor(true))
        hover(tooltip)
        assert.is_false(tooltip.contributors[1], "detached")
        hover(tooltip)
        assert.equals(1, #frames, "no section frame")
        assert.equals(1, #said)
    end)

    it("changes nothing without a contributor", function()
        local tooltip = tooltipOver(nil)
        hover(tooltip)
        assert.equals(0, #tooltip.contributors)
        -- The standard level, as ever: the sparkline closes it.
        assert.equals("30 days", frame.lines[#frame.lines][1])
        assert.is_nil(rightOf("Reagents"))
        assert.equals(1, #frames, "no section frame")
        assert.same({}, said)
    end)

    it("runs the real service over the golden carrier: a crafted item's book entry prices its reagent", function()
        local R = A.Core.Reagents
        local market = A.store:primary()
        local reagents = R.Service.new({
            sources = { { source = R.BookSource.new() } },
            prices = {
                latest = function(_, itemID)
                    local record = market:record(itemID)
                    if record == nil then
                        return nil
                    end
                    -- The newest span the record holds.
                    for _, name in ipairs({ "d1", "d7", "d14", "d30" }) do
                        local block = record.spans[name]
                        if block ~= nil then
                            return block.p05
                        end
                    end
                    return nil
                end,
            },
            recordOf = function(itemID)
                return market:record(itemID)
            end,
        })
        local tooltip = tooltipOver(reagents)
        hover(tooltip)
        local right = sectionRightOf("Reagents") or ""
        assert.is_not_nil(sectionRightOf("Reagents"), "the reagent line, in the section frame")
        assert.is_true(plain(right):find("p05 cost · 1 reagent", 1, true) ~= nil, right)
        assert.is_true(plain(right):find("output ", 1, true) ~= nil, "item 25 has a reference value")
        -- The one reagent is priced and the output known: the profit follows,
        -- over five makes (the book's `*5`).
        assert.is_true(plain(right):find(" -> ", 1, true) ~= nil, "the profit after the cost")
        assert.is_true(plain(right):find(" ×5)", 1, true) ~= nil, right)
        assert.same({}, said)
        shift = true
        tooltip:onModifier("LSHIFT")
        -- The detail block is the section frame's, whole; the footer the primary's.
        assert.same({
            "Reagents (p05)",
            "  Hardened Stone  ×2",
            "Profit",
            "Crafts",
        }, {
            section().lines[1][1],
            section().lines[2][1],
            section().lines[3][1],
            section().lines[4][1],
        })
        assert.equals(4, #section().lines)
        assert.equals(FOOTER_25, frame.lines[#frame.lines][1])
    end)

    ---------------------------------------------------------- a section alone

    -- The contributor is asked before the record is consulted (SPEC 7.5.2): an
    -- item the market has no record of gets its section alone, under the
    -- header, in the primary frame; nothing without an answer.
    describe("a section alone", function()
        it("stands in the primary frame, under the header, for an item the market has no record of", function()
            local contributor, calls = newContributor()
            local tooltip = tooltipOver(contributor)
            hover(tooltip, 123456)
            assert.equals(1, #calls.resolve, "the hook asks before consulting the record")
            assert.equals(123456, calls.resolve[1][1])
            assert.equals(1, #frames, "no section frame: the primary frame carries it")
            assert.is_true(frame.shown)
            assert.equals(TITLE, frame.lines[1][1])
            assert.equals(TARGET .. " · " .. MUTED .. "33m" .. RESET, frame.lines[1][2])
            assert.same({ { "Reagents", "p05 cost" } }, { frame.lines[2] })
            assert.equals(2, #frame.lines)
            assert.same({}, said)
        end)

        it("shows nothing alone without an answer, or without a contributor", function()
            local silent = {
                resolve = function()
                    return nil
                end,
                rows = function()
                    return {}
                end,
            }
            hover(tooltipOver(silent), 123456)
            assert.is_false(frame.shown)
            assert.is_false(tooltipOver(nil):isShown())
        end)

        it("rebuilds the lone block under Shift from the kept set, without asking twice", function()
            local contributor, calls = newContributor()
            local tooltip = tooltipOver(contributor)
            hover(tooltip, 123456)
            shift = true
            tooltip:onModifier("LSHIFT")
            assert.equals(1, #calls.resolve, "the lines are not re-read")
            assert.equals(2, #calls.rows)
            assert.is_true(calls.rows[2][2], "built for the detail level")
            assert.equals(2, #frame.lines, "the header and the block")
            assert.equals(TITLE, frame.lines[1][1])
            assert.is_true(frame.shown)
        end)

        it("goes down and comes back with Ctrl like any column", function()
            local tooltip = tooltipOver(newContributor())
            hover(tooltip, 123456)
            ctrl = true
            tooltip:onModifier("LCTRL")
            assert.is_false(frame.shown)
            ctrl = false
            tooltip:onModifier("LCTRL")
            assert.is_true(frame.shown)
            assert.equals(2, #frame.lines)
        end)

        it("gets nothing of a collapsed owner", function()
            gameTooltip.collapsed = true
            hover(tooltipOver(newContributor()), 123456)
            assert.is_false(frame.shown)
            assert.same({}, said)
        end)

        it("runs the real service over a recipe item the market never listed", function()
            local R = A.Core.Reagents
            local market = A.store:primary()
            local reagents = R.Service.new({
                sources = {
                    { source = R.TooltipSource.new({ resolver = R.Service.chain({ A.Core.FeedNames.new() }) }) },
                },
                prices = {
                    latest = function(_, itemID)
                        local record = market:record(itemID)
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
                },
                recordOf = function(itemID)
                    return market:record(itemID)
                end,
            })
            tooltipOver(reagents):onTooltip(gameTooltip, {
                id = 2450,
                type = "item",
                lines = {
                    { leftText = "Recipe: Swiftness Potion" },
                    { leftText = "" },
                    { leftText = "Swiftness Potion" },
                    { leftText = "Use: Teaches you how to make a Swiftness Potion." },
                    { leftText = "Hardened Stone" },
                    { leftText = "Requires Alchemy (60)" },
                },
            })
            -- Item 2450 is in no table of the carrier; its one reagent is named
            -- and priced, its output is not known to the market.
            assert.is_nil(market:record(2450))
            assert.is_true(frame.shown)
            assert.equals(1, #frames)
            assert.equals(TITLE, frame.lines[1][1])
            assert.equals("Reagents", frame.lines[2][1])
            local right = plain(frame.lines[2][2] or "")
            assert.is_true(right:find("p05 cost · 1 reagent", 1, true) ~= nil, right)
            assert.is_nil(right:find("output", 1, true), "no output, no profit")
            assert.is_nil(right:find("→", 1, true), right)
            assert.equals(2, #frame.lines)
            assert.same({}, said)
        end)
    end)
end)
