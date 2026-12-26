local ADDON, A = ...

-- Adapters/tip_column.lua - the column of attached frames (SPEC 7.5.3).
--
-- The tooltip's frames are shown, placed and hidden as one column: the
-- primary beside the owner, with the market rows of Core/tooltip_lines.lua;
-- then one frame per section a contributor built (SPEC 7.12), each a stack
-- gap under the one before, or above the primary when they would run off the
-- screen, the first still the nearest; the farthest come down when neither
-- side has room (Core/anchor.lua). The frames are created once and kept: the
-- primary named, as its sparkline needs, and clamped to the screen, as the one
-- frame was; a section named after it, not clamped, since the fit, not the
-- client, decides where it goes, and untitled, its first line in the text
-- font like the panel's lines. Each section follows the frame before it by a
-- a live anchor, so an owner that grows after the hook re-stacks the column
-- without a second pass.
--
-- Taint: every frame is ours and unprotected, and every write is cosmetic.
-- The owner is only read.

assert(
    type(A.Core) == "table" and type(A.Core.Anchor) == "table",
    ADDON .. ": A.Core.Anchor must be set before Adapters/tip_column.lua loads"
)
assert(
    type(A.ExtraTip) == "table" and type(A.ExtraTip.new) == "function",
    ADDON .. ": A.ExtraTip must be set before Adapters/tip_column.lua loads"
)

---@type AmdbAnchorModule
local Anchor = A.Core.Anchor
---@type AmdbExtraTip
local ExtraTip = A.ExtraTip

--- The rows of one frame of the column.
---@class AmdbTipPart
---@field rows AmdbTipRow[] the frame's lines

--- The column: the primary frame first, then one per section.
---@class AmdbTipColumn
---@field frames AmdbExtraTip[] created once and kept; [1] the primary
---@field parts AmdbTipPart[]|nil what the up column renders, one per frame; nil while it is down
---@field shown boolean true between `show` and `hide`
local Column = {}
Column.__index = Column
A.TipColumn = Column

-- How many sections the column holds. A section frame is named when it is
-- created, and a named frame is a global the compat manifest lists: so the
-- count is fixed here, and the tooltip adapter leaves a contributor beyond it
-- out and says so.
Column.MAX_SECTIONS = 2

--- Creates the column with its primary frame; a section's frame is created
--- the first time a section needs it, and kept.
---@return AmdbTipColumn column
function Column.new()
    return setmetatable({ frames = { ExtraTip.new(ExtraTip.FRAME_NAME, true) }, parts = nil, shown = false }, Column)
end

--- The frame that renders part `index`: the primary, or a section's - a
--- section untitled, so its one line is not in the template's header font.
---@param index integer 1-based among the parts
---@return AmdbExtraTip frame
function Column:frame(index)
    local frame = self.frames[index]
    if frame == nil then
        frame = ExtraTip.new("AuctiMoggerDatabaseSection" .. (index - 1), false, false)
        self.frames[index] = frame
    end
    return frame
end

---@return boolean shown
function Column:isShown()
    return self.shown
end

--- Takes every frame down. Safe to call when they are down.
function Column:hide()
    for index = 1, #self.frames do
        self.frames[index]:hide()
    end
    self.parts = nil
    self.shown = false
end

--- Renders every part into its frame and places the column (SPEC 7.5.3).
--- Whatever was up comes down first.
---@param owner AmdbTipOwner the tooltip the column attaches to
---@param parts AmdbTipPart[] the primary's rows first, then one per section
function Column:show(owner, parts)
    self:hide()
    for index = 1, #parts do
        self:frame(index):show(owner, parts[index].rows)
    end
    self.parts = parts
    self:place(owner)
    self.shown = true
end

--- Places the column by the edges things have now: the side once, from the
--- widest frame, so the frames stand in one line; then the sections, by the
--- fit over the heights they now have - one that fits again is rendered anew
--- from its part, one beyond the fit comes down. Nothing while the column is
--- down.
---@param owner AmdbTipOwner the tooltip the column attaches to
function Column:place(owner)
    local parts = self.parts
    if parts == nil then
        return
    end
    local lead = self.frames[1]
    local width = lead:width()
    for index = 2, #parts do
        local other = self:frame(index):width()
        if other ~= nil and (width == nil or other > width) then
            width = other
        end
    end
    local side = lead:place(owner, width)
    local heights = {}
    for index = 2, #parts do
        -- A height that cannot be read is false, not nil: a nil would leave the
        -- array with no length, and the fit would see no sections at all.
        heights[#heights + 1] = self:frame(index):height() or false
    end
    local bottom = lead:bottom()
    local screenBottom = ExtraTip.measure(UIParent, "GetBottom")
    local top = lead:top()
    local screenTop = ExtraTip.measure(UIParent, "GetTop")
    local roomBelow = bottom ~= nil and screenBottom ~= nil and (bottom - screenBottom) or nil
    local roomAbove = top ~= nil and screenTop ~= nil and (screenTop - top) or nil
    local direction, count = Anchor.fit(heights, roomBelow, roomAbove)
    local point, relativePoint, offsetY = Anchor.stackPoint(side, direction)
    local previous = lead
    for index = 2, #parts do
        local section = self:frame(index)
        if index - 1 <= count then
            if not section:isShown() then
                section:show(owner, parts[index].rows)
            end
            section:stack(previous.tip, point, relativePoint, offsetY)
            previous = section
        else
            section:hide()
        end
    end
end

return Column
