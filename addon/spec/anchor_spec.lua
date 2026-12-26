-- Specs for Core/anchor.lua: the side decision of SPEC 7.5.3 and the SetPoint
-- arguments that follow from it (section 10 "anchor").

local Loader = require("spec.helpers.loader")

local A = Loader.load(Loader.namespace(), "Core/anchor.lua")
local Anchor = A.Core.Anchor

describe("Anchor", function()
    it("registers into the namespace and returns its table", function()
        local namespace = Loader.namespace()
        local chunk = assert(loadfile(Loader.ROOT .. "/Core/anchor.lua"))
        local module = chunk(Loader.ADDON, namespace)
        assert.equals(namespace.Core.Anchor, module)
    end)

    it("keeps the gap and the vertical offset of SPEC 7.5.3, and the stack gap", function()
        assert.equals(8, Anchor.GAP)
        assert.equals(10, Anchor.TOP_OFFSET)
        assert.equals(4, Anchor.STACK_GAP)
    end)
end)

describe("Anchor.side", function()
    it("goes right while the frame fits between the owner and the screen edge", function()
        -- 600 + 8 + 200 = 808, well inside 1920.
        assert.equals("right", Anchor.side(400, 600, 200, 1920))
    end)

    it("stays right when the frame ends exactly on the screen's right edge", function()
        -- 600 + 8 + 312 = 920.
        assert.equals("right", Anchor.side(400, 600, 312, 920))
    end)

    it("mirrors to the left once the frame would cross the screen's right edge", function()
        -- One pixel over: 600 + 8 + 313 = 921.
        assert.equals("left", Anchor.side(400, 600, 313, 920))
        assert.equals("left", Anchor.side(1700, 1900, 200, 1920))
    end)

    it("counts the gap, so a frame that would only touch the edge still mirrors", function()
        -- 600 + 320 = 920 fits without the gap; with it, the frame crosses.
        assert.equals("left", Anchor.side(400, 600, 320, 920))
    end)

    it("reads the edges, not the owner's width, so an owner at the origin decides the same", function()
        assert.equals("right", Anchor.side(0, 300, 200, 1920))
        assert.equals("left", Anchor.side(0, 1800, 200, 1920))
    end)

    it("answers the default side for anything that is not four finite numbers", function()
        assert.equals("right", Anchor.side(nil, 600, 200, 1920))
        assert.equals("right", Anchor.side(400, nil, 200, 1920))
        assert.equals("right", Anchor.side(400, 600, nil, 1920))
        assert.equals("right", Anchor.side(400, 600, 200, nil))
        assert.equals("right", Anchor.side(400, 600, 0 / 0, 1920))
        assert.equals("right", Anchor.side(400, 600, math.huge, 1920))
        assert.equals("right", Anchor.side("400", 600, 200, 1920))
    end)
end)

describe("Anchor.fit", function()
    it("stacks everything below when it all fits below", function()
        -- 100 + 4 and 50 + 4: 158 of the 300 below.
        assert.same({ "below", 2 }, { Anchor.fit({ 100, 50 }, 300, 0) })
    end)

    it("counts each frame's height and its gap, so a run ending on the edge itself fits", function()
        assert.same({ "below", 2 }, { Anchor.fit({ 100, 50 }, 158, 0) })
        assert.same({ "above", 2 }, { Anchor.fit({ 100, 50 }, 157, 158) })
    end)

    it("stacks everything above when nothing fits below but everything above", function()
        assert.same({ "above", 2 }, { Anchor.fit({ 100, 50 }, 0, 300) })
    end)

    it("keeps the side with more room and the first frames: the farthest are left out", function()
        -- Below fits one; above none.
        assert.same({ "below", 1 }, { Anchor.fit({ 100, 50 }, 150, 10) })
        -- One on each side: below, the default.
        assert.same({ "below", 1 }, { Anchor.fit({ 100, 50 }, 104, 104) })
        -- Below none, above two of three: above, two.
        assert.same({ "above", 2 }, { Anchor.fit({ 100, 50, 40 }, 10, 200) })
    end)

    it("shows none when neither side has room", function()
        assert.same({ "below", 0 }, { Anchor.fit({ 100, 50 }, 0, 0) })
        assert.same({ "below", 0 }, { Anchor.fit({ 100, 50 }, -20, -20) })
    end)

    it("answers below and everything when the room below cannot be read, and no room above when that cannot", function()
        assert.same({ "below", 2 }, { Anchor.fit({ 100, 50 }, nil, 300) })
        assert.same({ "below", 2 }, { Anchor.fit({ 100, 50 }, 0 / 0, 300) })
        assert.same({ "below", 1 }, { Anchor.fit({ 100, 50 }, 104, nil) })
        assert.same({ "below", 1 }, { Anchor.fit({ 100, 50 }, 104, "lots") })
    end)

    it("reads a height that is not a finite number as its gap alone", function()
        assert.same({ "below", 2 }, { Anchor.fit({ nil, "tall" }, 8, 0) })
        assert.same({ "below", 2 }, { Anchor.fit({ false, false }, 8, 0) })
        assert.same({ "below", 2 }, { Anchor.fit({ -5, 0 / 0 }, 8, 0) })
    end)

    it("answers below and nothing for no sections", function()
        assert.same({ "below", 0 }, { Anchor.fit({}, 0, 0) })
        assert.same({ "below", 0 }, { Anchor.fit({}, nil, nil) })
    end)
end)

describe("Anchor.stackPoint", function()
    it("puts a section's top edge a gap under the frame before it, on the same side edge", function()
        assert.same({ "TOPLEFT", "BOTTOMLEFT", -4 }, { Anchor.stackPoint("right", "below") })
        assert.same({ "TOPRIGHT", "BOTTOMRIGHT", -4 }, { Anchor.stackPoint("left", "below") })
    end)

    it("puts a section's bottom edge a gap over the frame before it when the column stacks above", function()
        assert.same({ "BOTTOMLEFT", "TOPLEFT", 4 }, { Anchor.stackPoint("right", "above") })
        assert.same({ "BOTTOMRIGHT", "TOPRIGHT", 4 }, { Anchor.stackPoint("left", "above") })
    end)

    it("treats a side or a direction it does not know as right and below", function()
        ---@type any
        local side, direction = "sideways", "upwards"
        assert.same({ "TOPLEFT", "BOTTOMLEFT", -4 }, { Anchor.stackPoint(side, direction) })
    end)
end)

describe("Anchor.point", function()
    it("puts the frame's top-left at the owner's top-right, a gap and the offset apart", function()
        assert.same({ "TOPLEFT", "TOPRIGHT", 8, -10 }, { Anchor.point("right") })
    end)

    it("mirrors: the frame's top-right at the owner's top-left, the same height", function()
        assert.same({ "TOPRIGHT", "TOPLEFT", -8, -10 }, { Anchor.point("left") })
    end)

    it("treats a side it does not know as the right one", function()
        ---@type any
        local side = "sideways"
        assert.same({ "TOPLEFT", "TOPRIGHT", 8, -10 }, { Anchor.point(side) })
    end)
end)
