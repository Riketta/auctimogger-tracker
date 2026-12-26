local ADDON, A = ...

-- Adapters/item_index.lua - the client's item cache as a name resolver, and
-- the client's own `Use:` label (SPEC 7.12.6): the game side of every
-- contributor that reads a tooltip's names - the reagents' parser and the
-- crates' (SPEC 7.13).
--
-- The feed's `names` section answers most names. This index covers the rest:
-- on the first miss for a market it warms itself to that market's items in the
-- background - every tick a batch of ids through `C_Item.GetItemInfo`, which
-- makes the client request an item it does not hold yet, and
-- `GET_ITEM_INFO_RECEIVED` indexes each name as it arrives. One warm-up per
-- market per session; a client without `C_Item` gets an index that resolves
-- nothing and starts nothing. Only reads: no auction house, nothing protected.
--
-- `C_Item.GetItemInfo(itemID)` is the function both flavors document (the
-- generated API documentation of build 1.60.1.70790 and the retail one): it
-- answers positionally, the name first, and answers nothing for an item it
-- does not hold yet. There is no `GetItemInfoByID` on the Forever client - the
-- first in-game pass found the index waiting on it (SPEC 11, batch 11).

-- Wiring invariant of the TOC order, failed loudly rather than at the first call.
assert(type(A.Core) == "table", ADDON .. ": A.Core must be set before Adapters/item_index.lua loads")

---@class AmdbGameIndexDeps
---@field store AmdbStore the loaded markets, whose ids are warmed
---@field batch integer|nil ids read a tick; 40 when absent
---@field interval number|nil seconds between ticks; 0.25 when absent

---@class AmdbGameIndex
---@field index table<string, integer> lower-cased name -> the lowest item id carrying it
---@field warmed table<any, boolean> markets already queued this session (weak keys)
---@field pending integer[] ids still to read
---@field retry integer[] ids the client did not hold, for one more pass
---@field cursor integer the next pending id to read
---@field passes integer passes run over the uncached ids
---@field batch integer
---@field interval number
---@field ticker any|nil the running timer
---@field frame any|nil the event frame, created on the first warm-up
---@field listening boolean whether the event frame is registered
local Index = {}
Index.__index = Index

---@class AmdbItemIndexModule
---@field newIndex fun(deps: AmdbGameIndexDeps): AmdbGameIndex
---@field useLabel fun(): string|nil the client's `Use:` label, nil when it has none
local Items = {}
A.ItemIndex = Items

local DEFAULT_BATCH = 40
local DEFAULT_INTERVAL = 0.25
local RETRY_PASSES = 1

--- The client's item info reader, when it has one: `C_Item.GetItemInfo`,
--- handed an item id.
---@return (fun(itemID: integer): string)|nil read answers the name first
local function itemReader()
    local namespace = C_Item
    if type(namespace) ~= "table" then
        return nil
    end
    local read = namespace.GetItemInfo
    return type(read) == "function" and read or nil
end

--- The client's timer: a ticker while one is wanted, else a chain of
--- one-shot callbacks. Nil when the client has neither; a timer without
--- Cancel answers to a `cancelled` field the chain sets.
---@param interval number
---@param callback fun() run every interval
---@return any|nil timer
local function startTimer(interval, callback)
    local namespace = C_Timer
    if type(namespace) ~= "table" then
        return nil
    end
    if type(namespace.NewTicker) == "function" then
        local ok, ticker = pcall(namespace.NewTicker, interval, callback)
        -- The client hands out a callback object: userdata in game, a table in
        -- the specs.
        if ok and (type(ticker) == "table" or type(ticker) == "userdata") then
            return ticker
        end
    end
    if type(namespace.After) ~= "function" then
        return nil
    end
    local chain = { cancelled = false }
    local function step()
        if chain.cancelled then
            return
        end
        callback()
        pcall(namespace.After, interval, step)
    end
    pcall(namespace.After, interval, step)
    return chain
end

---@param timer any|nil
local function stopTimer(timer)
    if timer == nil then
        return
    end
    if type(timer.Cancel) == "function" then
        pcall(timer.Cancel, timer)
    elseif timer.cancelled ~= nil then
        timer.cancelled = true
    end
end

---@param deps AmdbGameIndexDeps
---@return AmdbGameIndex index
function Items.newIndex(deps)
    local batch = deps.batch
    if type(batch) ~= "number" or batch < 1 then
        batch = DEFAULT_BATCH
    end
    local interval = deps.interval
    if type(interval) ~= "number" or interval <= 0 then
        interval = DEFAULT_INTERVAL
    end
    return setmetatable({
        index = {},
        warmed = setmetatable({}, { __mode = "k" }),
        pending = {},
        retry = {},
        cursor = 1,
        passes = 0,
        batch = batch,
        interval = interval,
        ticker = nil,
        frame = nil,
        listening = false,
    }, Index)
end

--- Indexes one id if the client holds its name; true when it does. The read
--- itself makes the client request an item it does not hold yet. The answer
--- is positional, the name first; an item the client does not hold answers
--- nothing.
---@param itemID integer
---@return boolean named
function Index:read(itemID)
    local read = itemReader()
    if read == nil then
        return false
    end
    local ok, name = pcall(read, itemID)
    if not ok then
        return false
    end
    if issecretvalue and issecretvalue(name) then
        return false
    end
    if type(name) ~= "string" or name == "" then
        return false
    end
    local key = name:lower()
    local known = self.index[key]
    if known == nil or itemID < known then
        self.index[key] = itemID
    end
    return true
end

--- One tick: a batch of pending ids; the uncached ones get one more pass
--- (a name the client loads late is then read), and the timer stops.
function Index:tick()
    if self.cursor > #self.pending then
        if #self.retry > 0 and self.passes < RETRY_PASSES then
            self.pending, self.retry, self.cursor = self.retry, {}, 1
            self.passes = self.passes + 1
        else
            self:stop()
            return
        end
    end
    local last = math.min(self.cursor + self.batch - 1, #self.pending)
    for position = self.cursor, last do
        local id = self.pending[position]
        if not self:read(id) then
            self.retry[#self.retry + 1] = id
        end
    end
    self.cursor = last + 1
end

--- Registers for names as they arrive: once, on a frame of our own.
function Index:listen()
    if self.listening then
        return
    end
    self.listening = true
    local ok, frame = pcall(CreateFrame, "Frame")
    if not ok or type(frame) ~= "table" then
        return
    end
    self.frame = frame
    pcall(frame.RegisterEvent, frame, "GET_ITEM_INFO_RECEIVED")
    frame:SetScript("OnEvent", function(_, _, itemID, success)
        if success and type(itemID) == "number" then
            self:read(itemID)
        end
    end)
end

--- Starts the background warm-up when ids are pending and the client has
--- both an item reader and a timer; the event frame comes with the timer.
function Index:start()
    if self.ticker ~= nil or #self.pending == 0 or itemReader() == nil then
        return
    end
    self.ticker = startTimer(self.interval, function()
        self:tick()
    end)
    if self.ticker ~= nil then
        self:listen()
    end
end

--- Stops the warm-up.
function Index:stop()
    stopTimer(self.ticker)
    self.ticker = nil
end

--- Queues a market's unnamed exported items once per session.
---@param market AmdbMarket|nil
function Index:ensure(market)
    if market == nil or self.warmed[market] then
        return
    end
    self.warmed[market] = true
    local raw = market.raw
    local names = market.names
    local queued = {}
    for _, tableOf in ipairs({ raw.items, raw.commodities }) do
        for id in pairs(tableOf) do
            if names[id] == nil and not queued[id] then
                queued[id] = true
                self.pending[#self.pending + 1] = id
            end
        end
    end
    self:start()
end

--- The item id a display name resolves to in the client's cache, or nil.
--- Case-insensitive; the lowest id wins. The first miss for a market queues
--- its warm-up.
---@param name string
---@param market AmdbMarket|nil
---@return integer|nil itemID
function Index:resolve(name, market)
    if type(name) ~= "string" then
        return nil
    end
    self:ensure(market)
    return self.index[name:lower()]
end

--- How many names the index holds.
---@return integer count
function Index:size()
    local count = 0
    for _ in pairs(self.index) do
        count = count + 1
    end
    return count
end

--- The client's own `Use:` label, or nil where it has none: the source falls
--- back to the English spelling.
---@return string|nil label
function Items.useLabel()
    local label = USE_COLON
    if type(label) == "string" and #label > 0 then
        return label
    end
    return nil
end

return Items
