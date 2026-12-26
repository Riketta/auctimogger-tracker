-- Specs for Adapters/tip_column.lua: the column of attached frames of SPEC
-- 7.5.3 - the primary beside the owner, the sections stacked under it, over
-- it when they would run off the screen, the farthest left out when neither
-- side has room - shown, placed again and hidden as one.
--
-- CreateFrame is stubbed to hand out one recording GameTooltip per call, in
-- order: the primary first, then a frame per section. A frame's top edge sits
-- at 990 px; its bottom follows its height. The screen is 1920 x 1080 at
-- scale 1. The stubs go into _G with rawset.

local Loader = require("spec.helpers.loader")

local A = Loader.load(Loader.namespace(), "Core/anchor.lua", "Adapters/extra_tip.lua", "Adapters/tip_column.lua")
local Column = A.TipColumn

local PRIMARY = "AuctiMoggerDatabaseTip"

--- A GameTooltip that records what the addon does to it, with a layout.
---@param height number the frame's height in UI units
---@param width number the frame's width in UI units
---@return table frame
local function newTipFrame(height, width)
    local frame = { lines = {}, points = {}, shown = false, height = height, width = width, scale = 1 }
    function frame:SetFrameStrata() end
    function frame:SetClampedToScreen(clamped)
        self.clamped = clamped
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
    function frame:NumLines()
        return #self.lines
    end
    function frame:Show()
        self.shown = true
    end
    function frame:Hide()
        self.shown = false
    end
    function frame:GetWidth()
        return self.width
    end
    function frame:GetHeight()
        return self.height
    end
    function frame:GetTop()
        return 990
    end
    function frame:GetBottom()
        return 990 - self.height
    end
    function frame:GetEffectiveScale()
        return self.scale
    end
    function frame:GetName()
        return self.name
    end
    return frame
end

--- A region with layout, in pixels at scale 1.
---@param left number
---@param right number
---@param bottom number|nil
---@param top number|nil
---@return table region
local function region(left, right, bottom, top)
    return {
        GetLeft = function()
            return left
        end,
        GetRight = function()
            return right
        end,
        GetBottom = function()
            return bottom
        end,
        GetTop = function()
            return top
        end,
        GetEffectiveScale = function()
            return 1
        end,
    }
end

--- The parts of a column of `count` frames: the primary, then sections of one line each.
---@param count integer
---@return table parts
local function parts(count)
    local out = { { rows = { { left = "primary" } } } }
    local names = { "one", "two", "three" }
    for index = 2, count do
        out[index] = { rows = { { left = names[index - 1] } } }
    end
    return out
end

describe("the tip column", function()
    local created
    local frames
    local sizes
    local widths
    local screen
    local owner
    local saved

    local STUBS = { "CreateFrame", "UIParent", "issecretvalue" }

    before_each(function()
        saved = {}
        for _, name in ipairs(STUBS) do
            saved[name] = rawget(_G, name)
        end
        created = {}
        frames = {}
        sizes = {}
        widths = {}
        rawset(_G, "CreateFrame", function(kind, name)
            created[#created + 1] = { kind, name }
            local made = newTipFrame(sizes[#frames + 1] or 100, widths[#frames + 1] or 200)
            made.name = name
            frames[#frames + 1] = made
            return made
        end)
        rawset(_G, "issecretvalue", nil)
        screen = region(0, 1920, 0, 1080)
        rawset(_G, "UIParent", screen)
        owner = region(400, 600, 800, 1000)
    end)

    after_each(function()
        for _, name in ipairs(STUBS) do
            rawset(_G, name, saved[name])
        end
    end)

    it("registers into the namespace and returns its table", function()
        local namespace = Loader.load(Loader.namespace(), "Core/anchor.lua", "Adapters/extra_tip.lua")
        local chunk = assert(loadfile(Loader.ROOT .. "/Adapters/tip_column.lua"))
        local module = chunk(Loader.ADDON, namespace)
        assert.equals(namespace.TipColumn, module)
        assert.equals(2, module.MAX_SECTIONS)
    end)

    it(
        "creates the primary when it is built, named and clamped, and a section's frame only when a section first shows",
        function()
            local column = Column.new()
            assert.same({ { "GameTooltip", PRIMARY } }, created)
            assert.is_true(frames[1].clamped)
            assert.is_false(column:isShown())
            column:show(owner, parts(1))
            assert.equals(1, #created)
            assert.is_true(column:isShown())
            column:show(owner, parts(2))
            assert.same({ "GameTooltip", "AuctiMoggerDatabaseSection1" }, created[2])
            assert.is_false(frames[2].clamped)
            assert.equals("GameTooltipText", frames[2].textLeft1Font, "a section's first line in the text font")
            -- Kept: a second show creates nothing.
            column:show(owner, parts(2))
            assert.equals(2, #created)
        end
    )

    it("renders each part into its own frame, the primary beside the owner", function()
        local column = Column.new()
        column:show(owner, { { rows = { { left = "primary" } } }, { rows = { { left = "one" }, { left = "two" } } } })
        assert.same({ { "primary" } }, frames[1].lines)
        assert.same({ { "one" }, { "two" } }, frames[2].lines)
        assert.equals(owner, frames[1].owner)
        assert.equals(owner, frames[2].owner)
        assert.same({ { "TOPLEFT", owner, "TOPRIGHT", 8, -10 } }, frames[1].points)
    end)

    it("stacks the sections under the primary, a gap apart, each on the frame before it", function()
        sizes = { 100, 50, 50 }
        local column = Column.new()
        column:show(owner, parts(3))
        -- The primary's bottom is 890 px over the screen's: 108 px of sections fit under it.
        assert.same({ { "TOPLEFT", frames[1], "BOTTOMLEFT", 0, -4 } }, frames[2].points)
        assert.same({ { "TOPLEFT", frames[2], "BOTTOMLEFT", 0, -4 } }, frames[3].points)
        assert.is_true(frames[3].shown)
    end)

    it("stacks them above the primary when they would run off the screen's bottom", function()
        -- 40 px below the primary, 210 above it.
        rawset(_G, "UIParent", region(0, 1920, 850, 1200))
        sizes = { 100, 50, 50 }
        local column = Column.new()
        column:show(owner, parts(3))
        assert.same({ { "BOTTOMLEFT", frames[1], "TOPLEFT", 0, 4 } }, frames[2].points)
        assert.same({ { "BOTTOMLEFT", frames[2], "TOPLEFT", 0, 4 } }, frames[3].points)
        assert.is_true(frames[3].shown)
    end)

    it("takes the farthest down when neither side has room for all, and brings it back when one has", function()
        -- 40 px below, 90 above: one fits above.
        rawset(_G, "UIParent", region(0, 1920, 850, 1080))
        sizes = { 100, 50, 50 }
        local column = Column.new()
        column:show(owner, parts(3))
        assert.same({ { "BOTTOMLEFT", frames[1], "TOPLEFT", 0, 4 } }, frames[2].points)
        assert.is_false(frames[3].shown, "the farthest is left out")
        -- The owner moved up: room below now, and the whole column turns under.
        rawset(_G, "UIParent", region(0, 1920, 0, 1080))
        column:place(owner)
        assert.is_true(frames[3].shown)
        assert.same({ { "two" } }, frames[3].lines, "rendered anew from its part")
        assert.same({ { "TOPLEFT", frames[2], "BOTTOMLEFT", 0, -4 } }, frames[3].points)
        assert.same({ { "TOPLEFT", frames[1], "BOTTOMLEFT", 0, -4 } }, frames[2].points)
    end)

    it("decides the side once, from the widest frame, so the frames stand in one line", function()
        -- 1712 + 8 + 200 = 1920: the primary alone fits on the right; a 300 px section does not.
        owner = region(1512, 1712, 800, 1000)
        sizes = { 100, 50 }
        widths = { 200, 300 }
        local column = Column.new()
        column:show(owner, parts(2))
        assert.same({ { "TOPRIGHT", owner, "TOPLEFT", -8, -10 } }, frames[1].points)
        assert.same({ { "TOPRIGHT", frames[1], "BOTTOMRIGHT", 0, -4 } }, frames[2].points)
    end)

    it("takes every frame down together, and places nothing while down", function()
        local column = Column.new()
        column:show(owner, parts(2))
        column:hide()
        assert.is_false(column:isShown())
        assert.is_false(frames[1].shown)
        assert.is_false(frames[2].shown)
        frames[1].points = {}
        column:place(owner)
        assert.same({}, frames[1].points)
    end)

    it("stacks below, all of it, when the screen's edges cannot be read", function()
        rawset(_G, "UIParent", {
            GetRight = function()
                return 1920
            end,
            GetEffectiveScale = function()
                return 1
            end,
        })
        local column = Column.new()
        column:show(owner, parts(2))
        assert.same({ { "TOPLEFT", frames[1], "BOTTOMLEFT", 0, -4 } }, frames[2].points)
        assert.is_true(frames[2].shown)
    end)

    it("places a column of one frame like the one frame it is", function()
        local column = Column.new()
        column:show(owner, parts(1))
        assert.equals(1, #created)
        assert.same({ { "TOPLEFT", owner, "TOPRIGHT", 8, -10 } }, frames[1].points)
        assert.same({ { "primary" } }, frames[1].lines)
    end)
end)
