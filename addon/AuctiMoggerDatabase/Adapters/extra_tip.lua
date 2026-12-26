local _, A = ...

-- Adapters/extra_tip.lua - the attached frame.
--
-- One GameTooltip of our own (decision 6: the game's tooltip is never
-- modified), filled through the native AddLine / AddDoubleLine and placed
-- beside its owner (SPEC 7.5.3). It is created once and shown for one owner
-- at a time: every show starts by hiding, so nothing of the previous tooltip
-- lingers, and sets the owner it is shown for. That owner is the tooltip the
-- frame attaches to, and it is set on every show: the default UI's comparison
-- tooltips, which stand beside the item tooltip as this frame does, do the
-- same on each comparison, and so do LibExtraTip and TSM. A frame whose owner
-- was set once, at creation, stayed down in game once it had been hidden:
-- Show() ran, raised nothing, and IsShown() answered false.
--
-- The primary frame of a column (Adapters/tip_column.lua) is created with its
-- own name, clamped to the screen as this one frame was; a section with a
-- name of its own and unclamped, since the column's fit (Core/anchor.lua)
-- decides where it goes, and the client must not shift it over the primary.
--
-- Taint: the frame is ours and unprotected, and every write is cosmetic, so
-- nothing is combat-gated. The owner is only read, and every layout read is
-- pcall'd and screened: a secret or unreadable number is simply missing, and
-- a missing number leaves the frame on its default side (Core/anchor.lua).

---@type AmdbAnchorModule
local Anchor = A.Core.Anchor

--- The slice of the client's GameTooltip this file calls. The client's frame
--- types are declared nowhere in this workspace, so the methods are listed.
---@class AmdbTipFrame
---@field SetFrameStrata fun(self: AmdbTipFrame, strata: string)
---@field SetClampedToScreen fun(self: AmdbTipFrame, clamped: boolean)
---@field SetOwner fun(self: AmdbTipFrame, owner: table, anchor: string)
---@field ClearLines fun(self: AmdbTipFrame)
---@field ClearAllPoints fun(self: AmdbTipFrame)
---@field SetPoint fun(self: AmdbTipFrame, point: string, relativeTo: table, relativePoint: string, offsetX: number, offsetY: number)
---@field AddLine fun(self: AmdbTipFrame, text: string, r: number, g: number, b: number)
---@field AddDoubleLine fun(self: AmdbTipFrame, left: string, right: string, lR: number, lG: number, lB: number, rR: number, rG: number, rB: number)
---@field Show fun(self: AmdbTipFrame)
---@field Hide fun(self: AmdbTipFrame)
---@field GetWidth fun(self: AmdbTipFrame): number
---@field GetHeight fun(self: AmdbTipFrame): number
---@field GetTop fun(self: AmdbTipFrame): number
---@field GetBottom fun(self: AmdbTipFrame): number
---@field GetEffectiveScale fun(self: AmdbTipFrame): number
---@field GetName fun(self: AmdbTipFrame): string
---@field NumLines fun(self: AmdbTipFrame): number
---@field CreateTexture fun(self: AmdbTipFrame, name: nil, layer: string, template: nil): AmdbTipTexture
---@field TextLeft1 AmdbTipText|nil the first line's left font string: the one the template titles
---@field TextRight1 AmdbTipText|nil the first line's right font string
---@field textLeft1Font string|nil the font name the client reads for `TextLeft1` at load (SharedTooltip_OnLoad)
---@field textRight1Font string|nil the same for `TextRight1`

--- The slice of a font string this file sets a font object on.
---@class AmdbTipText
---@field SetFontObject fun(self: AmdbTipText, font: string)

--- The slice of a texture this file draws a sparkline bar with.
---@class AmdbTipTexture
---@field SetColorTexture fun(self: AmdbTipTexture, r: number, g: number, b: number, a: number)
---@field ClearAllPoints fun(self: AmdbTipTexture)
---@field SetPoint fun(self: AmdbTipTexture, point: string, relativeTo: table, relativePoint: string, offsetX: number, offsetY: number)
---@field SetWidth fun(self: AmdbTipTexture, width: number)
---@field SetHeight fun(self: AmdbTipTexture, height: number)
---@field Show fun(self: AmdbTipTexture)
---@field Hide fun(self: AmdbTipTexture)

--- The slice of an owner tooltip this file reads.
---@class AmdbTipOwner
---@field GetLeft fun(self: AmdbTipOwner): number
---@field GetRight fun(self: AmdbTipOwner): number
---@field GetEffectiveScale fun(self: AmdbTipOwner): number

--- One sparkline to draw: the row it belongs to, and its bars.
---@class AmdbTipSpark
---@field line integer the row's 1-based index in the frame
---@field bars integer[] one byte a day

-- The sparkline (SPEC 7.6): one bar a day, standing on the bottom edge of its
-- row. A bar is as tall as its day's low is high against the reference.
local MAX_BARS = 30
local BAR_WIDTH = 3
local BAR_PITCH = 4
local BAR_HEIGHT = 10
-- Room left of the bars for the row's caption, so the bars begin at the same
-- place whatever the caption's width.
local BAR_INSET = 60

-- The bars are drawn in the house "muted" color of SPEC 7.5.4.
local BAR_COLOR = { 0.60, 0.63, 0.70 }

--- A layout number a frame's getter answers, or nil when the getter is
--- missing, raises, answers a secret value or answers anything but a finite
--- number. A secret value is screened before it is compared: comparing one
--- raises.
---@param object any the frame or region read
---@param method string its getter
---@return number|nil value
local function read(object, method)
    if type(object) ~= "table" then
        return nil
    end
    local getter = object[method]
    if type(getter) ~= "function" then
        return nil
    end
    local ok, value = pcall(getter, object)
    if not ok then
        return nil
    end
    if issecretvalue and issecretvalue(value) then
        return nil
    end
    if type(value) ~= "number" or value ~= value or value == math.huge or value == -math.huge then
        return nil
    end
    return value
end

--- A layout number in pixels: the getter's answer times the frame's effective
--- scale, so every frame reads in one coordinate space whatever its scale.
---@param object any the frame or region read
---@param method string its getter
---@return number|nil pixels
local function scaled(object, method)
    local value = read(object, method)
    local scale = read(object, "GetEffectiveScale")
    if value == nil or scale == nil or scale <= 0 then
        return nil
    end
    return value * scale
end

--- Takes the header font off a frame's first line: the two names the client
--- reads at load (`SharedTooltip_OnLoad` sets `TextLeft1` by `textLeft1Font`)
--- and the font objects themselves, since the load has already run. The
--- client's own way is `SharedNoHeaderTooltipTemplate`, two KeyValues of these
--- names; here from Lua, each under pcall: a client without the font strings
--- keeps the header font, and nothing raises.
---@param tip AmdbTipFrame
local function untitle(tip)
    tip.textLeft1Font = "GameTooltipText"
    tip.textRight1Font = "GameTooltipText"
    for _, key in ipairs({ "TextLeft1", "TextRight1" }) do
        local fontString = tip[key]
        if type(fontString) == "table" and type(fontString.SetFontObject) == "function" then
            pcall(fontString.SetFontObject, fontString, "GameTooltipText")
        end
    end
end

--- The attached frame, and whether it is up.
---@class AmdbExtraTip
---@field tip AmdbTipFrame the frame
---@field bars AmdbTipTexture[] created on demand, at most MAX_BARS
---@field shown boolean true between `show` and `hide`
---@field side AmdbAnchorSide|nil the side `place` last put the frame on
local ExtraTip = {}
ExtraTip.__index = ExtraTip
A.ExtraTip = ExtraTip

-- The primary frame's name. A named GameTooltip names its font strings
-- `<name>TextLeft<n>`, which is how a sparkline finds its own row.
ExtraTip.FRAME_NAME = "AuctiMoggerDatabaseTip"

--- Creates a frame (SPEC 7.4): a GameTooltip on the tooltip stratum, named
--- when `name` is given (the primary's name lets a sparkline find its rows),
--- clamped to the screen unless told otherwise. A titled frame keeps the
--- template's header font on its first line, as the client's own tooltips
--- title theirs; an untitled one - a section - takes the text font there,
--- the client's `SharedNoHeaderTooltipTemplate` applied from Lua: a section's
--- one line is data, and in the header font it read larger than the panel's
--- lines in game. It has no owner until it is shown: the owner is the tooltip
--- it attaches to, set by each show.
---@param name string|nil the frame's name
---@param clamped boolean|nil whether the client may shift it onto the screen; true unless false
---@param titled boolean|nil whether the first line is a title in the header font; true unless false
---@return AmdbExtraTip extra
function ExtraTip.new(name, clamped, titled)
    ---@type AmdbTipFrame
    local tip = CreateFrame("GameTooltip", name, UIParent, "GameTooltipTemplate")
    tip:SetFrameStrata("TOOLTIP")
    tip:SetClampedToScreen(clamped ~= false)
    if titled == false then
        untitle(tip)
    end
    return setmetatable({ tip = tip, bars = {}, shown = false, side = nil }, ExtraTip)
end

--- A layout number of any frame or region in pixels, for the column that
--- reads its frames and the screen alike; nil when it cannot be read.
---@param object any the frame or region read
---@param method string its getter
---@return number|nil pixels
function ExtraTip.measure(object, method)
    return scaled(object, method)
end

---@return number|nil pixels
function ExtraTip:width()
    return scaled(self.tip, "GetWidth")
end

---@return number|nil pixels
function ExtraTip:height()
    return scaled(self.tip, "GetHeight")
end

---@return number|nil pixels
function ExtraTip:top()
    return scaled(self.tip, "GetTop")
end

---@return number|nil pixels
function ExtraTip:bottom()
    return scaled(self.tip, "GetBottom")
end

---@return boolean shown
function ExtraTip:isShown()
    return self.shown
end

--- Takes the frame down, bars included. Safe to call when it is already down.
function ExtraTip:hide()
    self.tip:Hide()
    self.shown = false
    for index = 1, #self.bars do
        self.bars[index]:Hide()
    end
end

--- The bar of one day, created on first use. Nil when this client cannot draw
--- one: the sparkline is decoration, so it is skipped rather than raised.
---@param index integer 1-based
---@return AmdbTipTexture|nil bar
function ExtraTip:bar(index)
    local bar = self.bars[index]
    if bar == nil then
        local create = self.tip.CreateTexture
        if type(create) ~= "function" then
            return nil
        end
        ---@type AmdbTipTexture
        local texture = create(self.tip, nil, "BACKGROUND", nil)
        if type(texture) ~= "table" or type(texture.SetColorTexture) ~= "function" then
            return nil
        end
        texture:SetColorTexture(BAR_COLOR[1], BAR_COLOR[2], BAR_COLOR[3], 1)
        self.bars[index] = texture
        bar = texture
    end
    return bar
end

--- Draws one sparkline beside its row: on the last `MAX_BARS` days when the
--- series is longer, the most recent day on the right. The bars hang on the
--- row's own font string, so they follow the row wherever the client lays
--- it out, whatever the tooltip's padding.
---@param spark AmdbTipSpark
function ExtraTip:draw(spark)
    local name = self.tip:GetName()
    if type(name) ~= "string" then
        return
    end
    -- The convention Blizzard's own code reads a tooltip's lines by.
    local caption = rawget(_G, name .. "TextLeft" .. spark.line)
    if type(caption) ~= "table" then
        return
    end
    local bars = spark.bars
    local count = math.min(#bars, MAX_BARS)
    local first = #bars - count + 1
    for index = 1, count do
        local bar = self:bar(index)
        if bar == nil then
            return
        end
        local value = bars[first + index - 1]
        bar:ClearAllPoints()
        bar:SetPoint("BOTTOMLEFT", caption, "BOTTOMLEFT", BAR_INSET + (index - 1) * BAR_PITCH, 0)
        bar:SetWidth(BAR_WIDTH)
        bar:SetHeight(math.max(1, math.floor(value / 255 * BAR_HEIGHT + 0.5)))
        bar:Show()
    end
end

--- Puts the frame beside its owner (SPEC 7.5.3): on the side Core/anchor.lua
--- picks from the owner's edges, the frame's width and the screen's right
--- edge, all read in pixels. Called again while the frame is up, once its
--- owner is shown or resized: the first placement reads the edges the owner
--- had before the game laid it out.
---@param owner AmdbTipOwner the tooltip the frame attaches to
---@param width number|nil the width to decide the side by, when the frame is one of a column; its own otherwise
---@return AmdbAnchorSide side
function ExtraTip:place(owner, width)
    local tip = self.tip
    local side = Anchor.side(
        scaled(owner, "GetLeft"),
        scaled(owner, "GetRight"),
        width or scaled(tip, "GetWidth"),
        scaled(UIParent, "GetRight")
    )
    local point, relativePoint, offsetX, offsetY = Anchor.point(side)
    tip:ClearAllPoints()
    tip:SetPoint(point, owner, relativePoint, offsetX, offsetY)
    self.side = side
    return side
end

--- Puts the frame at a stack position relative to `previous`, the column's
--- frame before it, by the arguments Core/anchor.lua gives (SPEC 7.5.3). The
--- rows stay what `show` rendered.
---@param previous AmdbTipFrame the frame before this one in the column
---@param point string this frame's own point
---@param relativePoint string the previous frame's point it attaches to
---@param offsetY number in pixels, positive upwards
function ExtraTip:stack(previous, point, relativePoint, offsetY)
    local tip = self.tip
    tip:ClearAllPoints()
    tip:SetPoint(point, previous, relativePoint, 0, offsetY)
end

--- Fills the frame with `rows` and shows it beside `owner`. A row with a
--- right-hand text is a double line; one without is a single line; one with
--- bars also draws its sparkline. Whatever was up before comes down first.
---
--- The owner is set on every show, before the lines. Setting it once, at
--- creation, is what left the frame down in game (the note at the top);
--- this is the order the default UI, LibExtraTip and TSM show a tooltip in.
--- No anchor of its own: the frame is placed by `place`.
---@param owner AmdbTipOwner the tooltip the frame attaches to
---@param rows AmdbTipRow[] the header and the basics at least
function ExtraTip:show(owner, rows)
    self:hide()
    local tip = self.tip
    tip:SetOwner(owner, "ANCHOR_NONE")
    tip:ClearLines()
    ---@type AmdbTipSpark[]
    local sparklines = {}
    for index = 1, #rows do
        local row = rows[index]
        if row.bars ~= nil then
            sparklines[#sparklines + 1] = { line = tip:NumLines() + 1, bars = row.bars }
        end
        if row.right ~= nil then
            tip:AddDoubleLine(row.left, row.right, 1, 1, 1, 1, 1, 1)
        else
            tip:AddLine(row.left, 1, 1, 1)
        end
    end
    -- Drawn before the frame is shown: the bars hang on rows that already
    -- exist, and follow them when the client lays the frame out.
    for index = 1, #sparklines do
        self:draw(sparklines[index])
    end
    tip:Show()
    self:place(owner)
    self.shown = true
end

return ExtraTip
