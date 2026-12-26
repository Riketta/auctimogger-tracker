local ADDON, A = ...

-- Adapters/tooltip.lua - the hooks, the lifecycle and Shift (SPEC 7.5).
--
-- Every item tooltip the game shows (bags, bank, mail, chat links, auction
-- house rows) ends in one of two entry points: the TooltipDataProcessor
-- post-call where the client has it, the OnTooltipSetItem script hook
-- otherwise - never both, or the frame would render twice. Both resolve what
-- the tooltip is showing, read the record and show the attached frame at
-- once, inside the hook. That is where the default UI's comparison tooltips,
-- LibExtraTip and TSM show theirs. The client calls the post-calls before it
-- shows the owner, and its GameTooltip_OnUpdate re-processes a shown tooltip
-- every 0.2 s, so a frame scheduled for a later frame would dip down at
-- every refresh. Because the owner is not laid out yet when the hook runs,
-- the frame is placed again when the owner is shown or resized.
--
-- The owner is only ever read. Its Show is not called, though LibExtraTip and
-- TSM call it for the final layout: the client's own code warns that a
-- tooltip shown by addon code taints what it reads back from it. Shift
-- rebuilds our own column at the other detail level, and Ctrl takes it down
-- while the key is held and brings it back on release, so nothing of ours
-- re-enters the game's tooltip code. A render that raises is reported once,
-- and a render that is re-entered while it runs is dropped on the spot.
--
-- What is shown is a column (Adapters/tip_column.lua): the primary frame with
-- the market rows, and one frame per section a contributor built (SPEC 7.12),
-- stacked under the primary, or over it, or left out, as its fit decides.
--
-- Taint: the hooks are the client's own (a post-call, HookScript) and the
-- frame is ours and unprotected. Nothing is combat-gated.

-- Wiring invariant of the TOC order, failed loudly rather than at the first call.
assert(
    type(A.TipColumn) == "table" and type(A.TipColumn.new) == "function",
    ADDON .. ": A.TipColumn must be set before Adapters/tooltip.lua loads"
)

---@type AmdbResolveModule
local Resolve = A.Core.Resolve
---@type AmdbTooltipLinesModule
local TooltipLines = A.Core.TooltipLines
---@type AmdbSettingsModule
local Preferences = A.Core.Settings
---@type AmdbTipColumn
local Column = A.TipColumn

---@alias AmdbHookPath "processor"|"script"|"none"

--- What a tooltip is showing: an item by id, or a battle pet by species.
---@class AmdbTipTarget
---@field kind AmdbResolveKind
---@field id integer

--- A target's record in the primary market, and where it was read from.
---@class AmdbTipSubject
---@field target AmdbTipTarget
---@field category AmdbCategory the record table: "item", "commodity" or "pet"
---@field record AmdbRecord a fresh decode
---@field market AmdbMarket the primary market it came from

--- One display of the attached frame.
---@class AmdbTipPending
---@field owner AmdbTipOwner the tooltip the column attaches to
---@field target AmdbTipTarget what the owner shows
---@field parts AmdbTipPart[] the column's frames, top to bottom: the market rows, then one part per section
---@field shift boolean the detail level the rows were built for
---@field sets table<integer, any> what each contributor answered at the hook, by index (SPEC 7.12, 7.13); nil where it answered nothing

--- What the tooltip adapter sees of a subsystem that adds a section (SPEC
--- 7.5.2, 7.12, 7.13): asked for a set at the hook, and for rows at each build.
--- A set is whatever the contributor answers; the adapter never looks inside it.
---@class AmdbTipContributor
---@field resolve fun(self: AmdbTipContributor, itemID: integer|nil, lines: string[]|nil, market: AmdbMarket|nil): any
---@field rows fun(self: AmdbTipContributor, set: any, context: AmdbTipContext): AmdbTipRow[]|nil

---@class AmdbTooltipDeps
---@field store AmdbStore
---@field settings AmdbSettings the live settings, read at call time
---@field say fun(text: string, level: AmdbReportLevel) where a render error is reported
---@field contributors AmdbTipContributor[]|nil optional, in order of priority: each adds a section (SPEC 7.12, 7.13); absent, nothing changes

---@class AmdbTooltip
---@field store AmdbStore
---@field settings AmdbSettings
---@field say fun(text: string, level: AmdbReportLevel)
---@field contributors (AmdbTipContributor|false)[] in order of priority; false once one raised (reported once, detached)
---@field column AmdbTipColumn the frames
---@field path AmdbHookPath the hook path in use; "none" until `register` ran
---@field busy boolean a render is running: a re-entrant display is dropped
---@field reported boolean true once the first error was reported
---@field watched boolean true once the owners' hooks are installed
---@field shown AmdbTipPending|nil what the shown frame renders; nil while it is hidden
---@field suppressed AmdbTipPending|nil what Ctrl holds down: built again on release; nil otherwise (SPEC 7.5.2)
local Tooltip = {}
Tooltip.__index = Tooltip
A.Tooltip = Tooltip

--- Whether a value is a plain number: screened first, because a secret value
--- must not even be compared.
---@param value any
---@return boolean plain
local function isNumber(value)
    if issecretvalue and issecretvalue(value) then
        return false
    end
    return type(value) == "number"
end

--- Whether a frame's boolean getter answers true. A missing getter, one that
--- raises and a secret answer all read as false.
---@param object any the frame read
---@param method string its getter
---@return boolean yes
local function answersTrue(object, method)
    if type(object) ~= "table" or type(object[method]) ~= "function" then
        return false
    end
    local ok, value = pcall(object[method], object)
    if not ok or issecretvalue and issecretvalue(value) then
        return false
    end
    return value == true
end

---@return boolean down
local function shiftDown()
    if type(IsShiftKeyDown) ~= "function" then
        return false
    end
    local ok, down = pcall(IsShiftKeyDown)
    return ok and down == true
end

--- Whether Ctrl is held: a missing API, or one that raises, reads as released.
---@return boolean down
local function ctrlDown()
    if type(IsControlKeyDown) ~= "function" then
        return false
    end
    local ok, down = pcall(IsControlKeyDown)
    return ok and down == true
end

--- Whether `owner` is one of the two tooltips we attach to (SPEC 7.5.1). The
--- globals are read at call time: comparison tooltips and every other frame
--- stay untouched.
---@param owner any
---@return boolean attached
local function isAttached(owner)
    return owner == rawget(_G, "GameTooltip") or owner == rawget(_G, "ItemRefTooltip")
end

--- Whether a processor payload describes a battle pet.
---@param data table the processor's payload
---@return boolean pet
local function isPetData(data)
    if type(Enum) ~= "table" then
        return false
    end
    local types = rawget(Enum, "TooltipDataType")
    if type(types) ~= "table" or types.BattlePet == nil then
        return false
    end
    local kind = rawget(data, "type")
    if issecretvalue and issecretvalue(kind) then
        return false
    end
    return kind == types.BattlePet
end

--- What the owner's own GetItem names, as a link: nil when there is none.
---@param owner any
---@return string|nil link
local function ownerLink(owner)
    if type(owner) ~= "table" or type(owner.GetItem) ~= "function" then
        return nil
    end
    local ok, _, link = pcall(owner.GetItem, owner)
    if not ok or issecretvalue and issecretvalue(link) then
        return nil
    end
    return type(link) == "string" and link or nil
end

--- What the owner's own GetItem names: the link is read under pcall and
--- screened, because a secret link is no link.
---@param owner any
---@return AmdbTipTarget|nil target
local function linkTarget(owner)
    local link = ownerLink(owner)
    if link == nil then
        return nil
    end
    local kind, id = Resolve.resolve(link)
    if kind == nil or id == nil then
        return nil
    end
    return { kind = kind, id = id }
end

--- What a tooltip is showing (SPEC 7.5.1): the processor payload's `id`, else
--- the owner's own item link.
---@param owner any
---@param data any the processor's payload, or nil on the script path
---@return AmdbTipTarget|nil target
local function resolve(owner, data)
    if type(data) == "table" then
        local id = rawget(data, "id")
        if isNumber(id) then
            local pet = isPetData(data)
            local found = pet and Resolve.species(id) or Resolve.item(id)
            if found ~= nil then
                return { kind = pet and "pet" or "item", id = found }
            end
        end
    end
    return linkTarget(owner)
end

--- The owner tooltip's left column, blank lines included: the processor
--- payload's lines on that path; on the script path, the lines the client
--- reads for the owner's link where `C_TooltipInfo` exists. Nil when neither
--- is at hand. A secret text reads as blank.
---@param owner any
---@param data any the processor's payload, or nil on the script path
---@return string[]|nil lines
local function linesOf(owner, data)
    local source = data
    if source == nil then
        local namespace = C_TooltipInfo
        if type(namespace) ~= "table" or type(namespace.GetHyperlink) ~= "function" then
            return nil
        end
        local link = ownerLink(owner)
        if link == nil then
            return nil
        end
        local ok, result = pcall(namespace.GetHyperlink, link)
        if not ok then
            return nil
        end
        source = result
    end
    if type(source) ~= "table" then
        return nil
    end
    local lines = rawget(source, "lines")
    if type(lines) ~= "table" then
        return nil
    end
    local out = {}
    for index = 1, #lines do
        local line = lines[index]
        local text = type(line) == "table" and rawget(line, "leftText") or nil
        if issecretvalue and issecretvalue(text) then
            text = nil
        end
        out[index] = type(text) == "string" and text or ""
    end
    return out
end

--- The record of a target in the primary market: items first, then
--- commodities (SPEC 5.3). Nil when no market is loaded or it lacks the item.
---@param store AmdbStore
---@param target AmdbTipTarget
---@return AmdbTipSubject|nil subject
local function locate(store, target)
    local market = store:primary()
    if market == nil then
        return nil
    end
    if target.kind == "pet" then
        local record = market:petRecord(target.id)
        if record ~= nil then
            return { target = target, category = "pet", record = record, market = market }
        end
        return nil
    end
    local category = "item"
    local record = market:record(target.id, "item")
    if record == nil then
        category = "commodity"
        record = market:record(target.id, "commodity")
    end
    if record == nil then
        return nil
    end
    return { target = target, category = category, record = record, market = market }
end

--- The record of the same item in every other loaded market, in slot order.
--- Nothing for a target the primary market has no record of: there is no
--- primary reference to compare the others against.
---@param store AmdbStore
---@param market AmdbMarket the primary market
---@param target AmdbTipTarget
---@param category AmdbCategory the record table the primary's record came from
---@return AmdbTipOther[] others
local function otherMarkets(store, market, target, category)
    local others = {}
    local markets = store:markets()
    for index = 1, #markets do
        local other = markets[index]
        if other ~= market then
            local record
            if target.kind == "pet" then
                record = other:petRecord(target.id)
            else
                record = other:record(target.id, category)
            end
            if record ~= nil then
                others[#others + 1] = { target = other.target, record = record }
            end
        end
    end
    return others
end

---@param deps AmdbTooltipDeps
---@return AmdbTooltip tooltip
function Tooltip.new(deps)
    local self = setmetatable({}, Tooltip)
    self.store = deps.store
    self.settings = deps.settings
    self.say = deps.say
    self.contributors = {}
    for index = 1, #(deps.contributors or {}) do
        self.contributors[index] = deps.contributors[index]
    end
    self.column = Column.new()
    self.path = "none"
    self.busy = false
    self.reported = false
    self.watched = false
    self.shown = nil
    self.suppressed = nil
    return self
end

--- The master switch, read from the live settings.
---@return boolean enabled
function Tooltip:isEnabled()
    return type(self.settings) == "table" and self.settings.enabled ~= false
end

--- The master switch in the other direction: switching off takes a shown
--- frame down at once.
---@param on boolean
function Tooltip:setEnabled(on)
    Preferences.setEnabled(self.settings, on)
    if not self:isEnabled() then
        self:hide()
    end
end

--- Whether the attached frame is up.
---@return boolean shown
function Tooltip:isShown()
    return self.shown ~= nil
end

--- Takes the frame down. Safe to call when it is already down. A display
--- Ctrl is holding down is forgotten with it: its owner is gone, or the
--- switch is off, and a release must not raise it again.
function Tooltip:hide()
    self.column:hide()
    self.shown = nil
    self.suppressed = nil
end

---@param err any what a render raised
function Tooltip:report(err)
    if self.reported then
        return
    end
    self.reported = true
    -- The sink must not turn a report into a second error.
    pcall(self.say, "tooltip error (reported once): " .. tostring(err), "bad")
end

--- The detail level to build for: Shift held, the settings allowing it, and
--- the owner not collapsed (a collapsed tooltip gets the basics only).
---@param owner any
---@return boolean detail
function Tooltip:detailWanted(owner)
    return self.settings.shiftDetail == true and shiftDown() and not answersTrue(owner, "IsTooltipCollapsed")
end

--- Everything the rows read besides the record. Without a category there is
--- no record: a section that stands alone reads the market, the level and the
--- collapse alone.
---@param market AmdbMarket the primary market
---@param target AmdbTipTarget
---@param category AmdbCategory|nil nil when the market has no record of the target
---@param owner any
---@param shift boolean the detail level to build for
---@return AmdbTipContext context
function Tooltip:context(market, target, category, owner, shift)
    local now = A.clock()
    return {
        itemID = target.kind == "item" and target.id or nil,
        speciesID = target.kind == "pet" and target.id or nil,
        category = category,
        target = market.target,
        marketAge = market:ageSeconds(now),
        auctionsAge = market:snapshotAge("auctions", now),
        commoditiesAge = market:snapshotAge("commodities", now),
        feedVersion = market.meta.version,
        others = category ~= nil and otherMarkets(self.store, market, target, category) or {},
        collapsed = answersTrue(owner, "IsTooltipCollapsed"),
        shift = shift,
        settings = self.settings,
    }
end

--- Asks every contributor for what it has on a target (SPEC 7.5.2, 7.12,
--- 7.13): the owner's lines are read here, at the hook, where the payload is
--- at hand. A battle pet, no market: nothing. A contributor that raises is
--- reported once and detached for the session; its slot answers nothing.
---@param owner any
---@param target AmdbTipTarget
---@param data any the processor's payload, or nil on the script path
---@return table<integer, any> sets by the contributors' index; nil where one answered nothing
function Tooltip:resolveSections(owner, target, data)
    local sets = {}
    if target.kind == "pet" then
        return sets
    end
    local market = self.store:primary()
    if market == nil then
        return sets
    end
    local lines = linesOf(owner, data)
    for index = 1, #self.contributors do
        local contributor = self.contributors[index]
        if contributor then
            local ok, set = pcall(contributor.resolve, contributor, target.id, lines, market)
            if not ok then
                self:report(set)
                self.contributors[index] = false
            else
                sets[index] = set
            end
        end
    end
    return sets
end

--- Builds the column's parts for a target and displays them at once (SPEC
--- 7.5.2). The contributor is asked first, whatever the market holds: an item
--- the primary market has no record of gets its section alone, under the
--- header, in the primary frame — a bind-on-pickup recipe, say — and nothing
--- at all without one. With a record, the primary's rows come from
--- `Core/tooltip_lines.lua` and a section is a frame of its own. `data` is the
--- processor's payload at the hook; a rebuild (Shift, or Ctrl released) passes
--- the set the contributor answered instead. While Ctrl is held the column
--- stays down and the display is kept, whatever asked for it: the hook, the
--- client's re-process, a Shift rebuild. So a release restores the column on
--- the processor path even without the modifier event, and a hover under Ctrl
--- shows nothing.
---@param owner any
---@param target AmdbTipTarget
---@param data any the processor's payload, or nil on the script path and on a rebuild
---@param kept table<integer, any>|nil the sets answered at the hook, on a rebuild
function Tooltip:prepare(owner, target, data, kept)
    local market = self.store:primary()
    if market == nil then
        self:hide()
        return
    end
    local subject = locate(self.store, target)
    local sets = kept ~= nil and kept or self:resolveSections(owner, target, data)
    local shift = self:detailWanted(owner)
    local category = subject ~= nil and subject.category or nil
    local context = self:context(market, target, category, owner, shift)
    local sections = self:sections(sets, context)
    local parts = {}
    if subject ~= nil then
        parts[1] = { rows = TooltipLines.build(subject.record, context) }
        for index = 1, #sections do
            parts[#parts + 1] = sections[index]
        end
    elseif #sections > 0 then
        parts[1] = { rows = self:alone(sections[1].rows, context) }
        for index = 2, #sections do
            parts[#parts + 1] = sections[index]
        end
    end
    if #parts == 0 then
        self:hide()
        return
    end
    local pending = { owner = owner, target = target, parts = parts, shift = shift, sets = sets }
    if ctrlDown() then
        self:suppress(pending)
        return
    end
    self.suppressed = nil
    self:display(pending)
end

--- The rows of a section that stands alone: the header, then the section's
--- rows — the primary frame's look, so the frame says whose it is and from
--- which market the prices come (SPEC 7.5.2).
---@param section AmdbTipRow[]
---@param context AmdbTipContext
---@return AmdbTipRow[] rows
function Tooltip:alone(section, context)
    local rows = { TooltipLines.header(context) }
    for index = 1, #section do
        rows[#rows + 1] = section[index]
    end
    return rows
end

--- Ctrl held (SPEC 7.5.2 step 7): the frame goes down and `pending` stays
--- what the owner shows, to be built again when the key is released.
---@param pending AmdbTipPending
function Tooltip:suppress(pending)
    self:hide()
    self.suppressed = pending
end

--- Builds a kept display again and shows the frame: the set the hook answered
--- is rendered, its lines are not re-read, and the detail level is read
--- afresh. A build that raised is reported.
---@param pending AmdbTipPending
function Tooltip:rebuild(pending)
    local ok, err = pcall(self.prepare, self, pending.owner, pending.target, nil, pending.sets)
    if not ok then
        self:report(err)
    end
end

--- The contributors' parts for their sets at the context's level, in order of
--- priority: a part is a section frame's rows under the primary (SPEC 7.5.2,
--- 7.12.7, 7.13.5); a contributor without a set or without rows adds none,
--- and a collapsed owner gets none. A contributor that raises is reported
--- once and detached for the session. More parts than the column holds are
--- left out from the last, reported once.
---@param sets table<integer, any>
---@param context AmdbTipContext
---@return AmdbTipPart[] parts
function Tooltip:sections(sets, context)
    local parts = {}
    if context.collapsed then
        return parts
    end
    for index = 1, #self.contributors do
        local contributor = self.contributors[index]
        local set = sets[index]
        if contributor and set ~= nil then
            local ok, rows = pcall(contributor.rows, contributor, set, context)
            if not ok then
                self:report(rows)
                self.contributors[index] = false
            elseif type(rows) == "table" and #rows > 0 then
                parts[#parts + 1] = { rows = rows }
            end
        end
    end
    if #parts > Column.MAX_SECTIONS then
        self:report(#parts .. " sections where the column holds " .. Column.MAX_SECTIONS .. ": the last are left out")
        for index = #parts, Column.MAX_SECTIONS + 1, -1 do
            parts[index] = nil
        end
    end
    return parts
end

--- Shows the column for `pending` beside its owner. The owner's own shown
--- state is not consulted: the hook runs before the game shows the owner. A
--- render that is re-entered while another runs is dropped, and one that
--- raised takes the column down and is reported.
---@param pending AmdbTipPending
function Tooltip:display(pending)
    if self.busy then
        return
    end
    self.busy = true
    local ok, err = pcall(self.column.show, self.column, pending.owner, pending.parts)
    self.busy = false
    if ok then
        self.shown = pending
    else
        -- Whatever a failed render left up comes down.
        pcall(self.column.hide, self.column)
        self:report(err)
    end
end

--- Places the shown frame again, by its owner's edges as they are now
--- (SPEC 7.5.3). Nothing while the frame is down. A placement that raised is
--- reported and leaves the frame up.
function Tooltip:replace()
    local shown = self.shown
    if shown == nil or self.busy then
        return
    end
    local ok, err = pcall(self.column.place, self.column, shown.owner)
    if not ok then
        self:report(err)
    end
end

--- The hook entry, for both paths: resolve what the owner shows, then show
--- the frame for it or take the frame down. Item data processed on another
--- tooltip (a comparison tooltip, an embedded one) is not ours to decorate,
--- and no reason to take the frame down: the owner's own clear and hide are.
---@param owner any the tooltip the post-call or the hook names
---@param data any the processor's payload; nil on the script path
function Tooltip:onTooltip(owner, data)
    if not isAttached(owner) then
        return
    end
    local ok, err = pcall(function()
        if not self:isEnabled() then
            self:hide()
            return
        end
        local target = resolve(owner, data)
        if target == nil then
            self:hide()
            return
        end
        self:prepare(owner, target, data, nil)
    end)
    if not ok then
        self:report(err)
    end
end

--- MODIFIER_STATE_CHANGED: a Shift press or release rebuilds a shown frame
--- at the other detail level (SPEC 7.5.2 step 6); a Ctrl key goes to
--- `onControl`. The owner is not touched.
---@param key any the modifier the event names ("LSHIFT", "RCTRL", ...)
function Tooltip:onModifier(key)
    if type(key) ~= "string" then
        return
    end
    if key:find("CTRL", 1, true) ~= nil then
        self:onControl()
        return
    end
    if key:find("SHIFT", 1, true) == nil then
        return
    end
    local shown = self.shown
    if shown == nil or self.busy then
        return
    end
    if self:detailWanted(shown.owner) == shown.shift then
        return
    end
    self:rebuild(shown)
end

--- A Ctrl key pressed or released (SPEC 7.5.2 step 7). The key's own state
--- is read, not the event's direction: with both Ctrl keys down, the first
--- release changes nothing. Held: a shown frame goes down, kept. Released:
--- the kept display is built again, at the level the keys say now. The owner
--- is not touched either way.
function Tooltip:onControl()
    if self.busy then
        return
    end
    if ctrlDown() then
        local shown = self.shown
        if shown ~= nil then
            self:suppress(shown)
        end
        return
    end
    local suppressed = self.suppressed
    self.suppressed = nil
    if suppressed ~= nil then
        self:rebuild(suppressed)
    end
end

--- Installs the hooks of one owner tooltip. The frame comes down with its
--- owner, whether the game clears it or hides it, and is placed again when
--- the owner is shown or resized: the hook ran before the owner's own Show,
--- by edges that may not have been the owner's last.
---@param frame any a GameTooltip or an ItemRefTooltip
function Tooltip:watchOwner(frame)
    for _, script in ipairs({ "OnTooltipCleared", "OnHide" }) do
        pcall(frame.HookScript, frame, script, function()
            self:hide()
        end)
    end
    for _, script in ipairs({ "OnShow", "OnSizeChanged" }) do
        pcall(frame.HookScript, frame, script, function()
            self:replace()
        end)
    end
end

--- The preferred path (SPEC 7.5.1): one post-call for items and, where the
--- client names the type, the same for battle pets.
---@return boolean installed
function Tooltip:registerProcessor()
    local processor = TooltipDataProcessor
    if type(processor) ~= "table" or type(processor.AddTooltipPostCall) ~= "function" then
        return false
    end
    local types = type(Enum) == "table" and rawget(Enum, "TooltipDataType") or nil
    local itemType = type(types) == "table" and rawget(types, "Item") or nil
    if itemType == nil then
        return false
    end
    -- The item type is the path; a failure here falls through to the scripts.
    local ok = pcall(processor.AddTooltipPostCall, itemType, function(tooltip, data)
        self:onTooltip(tooltip, data)
    end)
    if not ok then
        return false
    end
    self.path = "processor"
    -- The pet type is optional: without it, battle-pet tooltips get no frame.
    local petType = rawget(types, "BattlePet")
    if petType ~= nil then
        pcall(processor.AddTooltipPostCall, petType, function(tooltip, data)
            self:onTooltip(tooltip, data)
        end)
    end
    return true
end

--- The fallback path (SPEC 7.5.1): OnTooltipSetItem on the two frames.
function Tooltip:registerScripts()
    for _, name in ipairs({ "GameTooltip", "ItemRefTooltip" }) do
        local frame = rawget(_G, name)
        if type(frame) == "table" and type(frame.HookScript) == "function" then
            local ok = pcall(frame.HookScript, frame, "OnTooltipSetItem", function(tip)
                self:onTooltip(tip, nil)
            end)
            if ok then
                self.path = "script"
            end
        end
    end
end

--- Installs the hooks, once: the processor path where the client has it, the
--- script path otherwise, and the owner's hooks on both. Idempotent.
---@return AmdbHookPath path
function Tooltip:register()
    if self.path == "none" and not self:registerProcessor() then
        self:registerScripts()
    end
    if not self.watched then
        self.watched = true
        for _, name in ipairs({ "GameTooltip", "ItemRefTooltip" }) do
            local frame = rawget(_G, name)
            if type(frame) == "table" and type(frame.HookScript) == "function" then
                self:watchOwner(frame)
            end
        end
    end
    return self.path
end

return Tooltip
