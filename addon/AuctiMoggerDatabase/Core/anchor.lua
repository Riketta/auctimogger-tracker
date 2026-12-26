local _, A = ...
A.Core = A.Core or {}

-- Core/anchor.lua - where the attached frames go (pure Lua).
--
-- The primary frame stands beside the owner tooltip (SPEC 7.5.3): its top-left
-- at the owner's top-right, a gap apart, or mirrored to the owner's left when
-- the right side would cross the screen's right edge. The section frames
-- stack under it, each a small gap below the one before; above it when they
-- would run off the screen's bottom, the first still the nearest; and the
-- farthest are left out when neither side has room. Everything is decided
-- here from numbers already in one coordinate space; the adapter converts
-- with GetEffectiveScale, because a frame's rectangle and a screen edge are
-- only comparable once both are pixels. Nothing here reads a frame, a layout
-- value or a game global.

---@alias AmdbAnchorSide "right"|"left"

---@alias AmdbAnchorDirection "below"|"above"

---@class AmdbAnchorModule
---@field GAP number horizontal gap between the owner and the primary frame, in pixels
---@field TOP_OFFSET number the primary frame's top sits this far below the owner's top, in pixels
---@field STACK_GAP number vertical gap between two frames of the column, in pixels
---@field side fun(ownerLeft: any, ownerRight: any, frameWidth: any, screenRight: any): AmdbAnchorSide
---@field point fun(side: AmdbAnchorSide): string, string, number, number
---@field fit fun(heights: table, roomBelow: any, roomAbove: any): AmdbAnchorDirection, integer
---@field stackPoint fun(side: AmdbAnchorSide, direction: AmdbAnchorDirection): string, string, number
local Anchor = {}
A.Core.Anchor = Anchor

Anchor.GAP = 8
Anchor.TOP_OFFSET = 10
Anchor.STACK_GAP = 4

---@param value any
---@return boolean finite
local function isFinite(value)
    return type(value) == "number" and value == value and value ~= math.huge and value ~= -math.huge
end

--- The side the frame goes on (SPEC 7.5.3): the owner's right, unless the
--- frame placed there with the gap would cross the screen's right edge.
--- Anything that is not four finite numbers answers the default side: the
--- frame is clamped to the screen anyway, and a default is safer than a guess
--- made of a value that could not be read.
---@param ownerLeft any the owner's left edge
---@param ownerRight any the owner's right edge
---@param frameWidth any the frame's width
---@param screenRight any the screen's right edge
---@return AmdbAnchorSide side
function Anchor.side(ownerLeft, ownerRight, frameWidth, screenRight)
    if not (isFinite(ownerLeft) and isFinite(ownerRight) and isFinite(frameWidth) and isFinite(screenRight)) then
        return "right"
    end
    if ownerRight + Anchor.GAP + frameWidth > screenRight then
        return "left"
    end
    return "right"
end

--- The SetPoint arguments that put the frame on `side` of its owner. The
--- frame's top is the owner's top minus TOP_OFFSET on both sides.
---@param side AmdbAnchorSide
---@return string point the frame's own point
---@return string relativePoint the owner's point it attaches to
---@return number offsetX in pixels, positive to the right
---@return number offsetY in pixels, positive upwards
function Anchor.point(side)
    if side == "left" then
        return "TOPRIGHT", "TOPLEFT", -Anchor.GAP, -Anchor.TOP_OFFSET
    end
    return "TOPLEFT", "TOPRIGHT", Anchor.GAP, -Anchor.TOP_OFFSET
end

--- The longest run of frames from the first that fits in `room`: each takes
--- its height, read as zero when it is not a finite number, and a gap.
---@param heights table the frames' heights in pixels, in priority order
---@param room number pixels available
---@return integer count
local function fitting(heights, room)
    local used = 0
    local count = 0
    for index = 1, #heights do
        local height = heights[index]
        used = used + (isFinite(height) and math.max(0, height) or 0) + Anchor.STACK_GAP
        if used > room then
            break
        end
        count = index
    end
    return count
end

--- Where the section frames go (SPEC 7.5.3): below the primary when they all
--- fit there; above it when they all fit there and not below; otherwise on
--- the side with more room, as many as fit, and none when neither side has
--- any. Whatever is left out is the farthest from the primary, so the order
--- of priority survives both directions. A room below that is not a finite
--- number answers the default, below and all of them - as `side` answers the
--- right - since a room that could not be read must not hide a frame; a room
--- above that could not be read is no room. No sections answer "below", 0.
--- A height of false - one that could not be read - takes its gap alone;
--- nil would end the array early, so the column never sends it.
---@param heights table the section frames' heights in pixels, in priority order
---@param roomBelow any pixels between the primary's bottom and the screen's bottom
---@param roomAbove any pixels between the screen's top and the primary's top
---@return AmdbAnchorDirection direction
---@return integer count how many sections, from the first, to stack
function Anchor.fit(heights, roomBelow, roomAbove)
    local total = #heights
    if not isFinite(roomBelow) then
        return "below", total
    end
    local below = fitting(heights, roomBelow)
    if below == total then
        return "below", below
    end
    local above = isFinite(roomAbove) and fitting(heights, roomAbove) or 0
    if above == total then
        return "above", above
    end
    if above > below then
        return "above", above
    end
    return "below", below
end

--- The SetPoint arguments that put one section frame on `side` of the frame
--- before it: below, its top edge at the previous frame's bottom edge; above,
--- its bottom edge at the previous frame's top edge - a stack gap apart
--- either way, and on the same side edge as the frame before.
---@param side AmdbAnchorSide
---@param direction AmdbAnchorDirection
---@return string point the section's own point
---@return string relativePoint the previous frame's point it attaches to
---@return number offsetY in pixels, positive upwards
function Anchor.stackPoint(side, direction)
    local edge = side == "left" and "RIGHT" or "LEFT"
    if direction == "above" then
        return "BOTTOM" .. edge, "TOP" .. edge, Anchor.STACK_GAP
    end
    return "TOP" .. edge, "BOTTOM" .. edge, -Anchor.STACK_GAP
end

return Anchor
