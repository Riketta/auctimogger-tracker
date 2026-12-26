local _, A = ...
A.Core = A.Core or {}

-- Core/feed_names.lua - the name resolver over the feed's `names` section
-- (pure Lua, SPEC 7.12.6): a port implementation every contributor that reads
-- a tooltip's names shares - the reagents' parser and the crates' (SPEC 7.13).
--
-- The carrier's `names` section (SPEC 5.12) gives every exported item its
-- display name, so a name the game shows can be turned back into an item id.
-- The index is built once per market, on first use: the lower-cased name to
-- the lowest id that carries it, since two items may share one name. A
-- market without the section resolves nothing. Nothing here reads a game
-- global or a clock.

---@class AmdbFeedNames
---@field indexes table<AmdbMarket, table<string, integer>> weak in its keys: one index per market, built on first use
---@field sizes table<AmdbMarket, integer> names per market, for the status line
local FeedNames = {}
FeedNames.__index = FeedNames

--- A name resolver: a name the game shows, back to an item id (SPEC 7.12.2).
---@class AmdbNameResolver
---@field resolve fun(self: AmdbNameResolver, name: string, market: AmdbMarket|nil): integer|nil

---@class AmdbFeedNamesModule
---@field new fun(): AmdbFeedNames
---@field chain fun(resolvers: AmdbNameResolver[]): AmdbNameResolver
local Module = {}
A.Core.FeedNames = Module

--- One resolver that asks its members in order and answers the first id
--- (SPEC 7.12.6): the chain every contributor that reads a tooltip's names
--- is handed. Builds nothing until asked; the members keep their own caches.
---@param resolvers AmdbNameResolver[]
---@return AmdbNameResolver chain
function Module.chain(resolvers)
    return {
        resolve = function(_, name, market)
            for index = 1, #resolvers do
                local member = resolvers[index]
                local id = member:resolve(name, market)
                if id ~= nil then
                    return id
                end
            end
            return nil
        end,
    }
end

---@return AmdbFeedNames resolver
function Module.new()
    return setmetatable({
        indexes = setmetatable({}, { __mode = "k" }),
        sizes = setmetatable({}, { __mode = "k" }),
    }, FeedNames)
end

--- The index of one market: lower-cased name -> the lowest id carrying it.
--- Built once; a market without names has an empty index.
---@param market AmdbMarket|nil
---@return table<string, integer> index
function FeedNames:index(market)
    local index = self.indexes[market]
    if index ~= nil then
        return index
    end
    index = {}
    local count = 0
    local names = market ~= nil and market.names or nil
    if type(names) == "table" then
        for id, name in pairs(names) do
            count = count + 1
            local key = name:lower()
            local known = index[key]
            if known == nil or id < known then
                index[key] = id
            end
        end
    end
    -- No market is no key: the empty index is answered, not kept.
    if market ~= nil then
        self.indexes[market] = index
        self.sizes[market] = count
    end
    return index
end

--- The item id a display name resolves to, or nil. Case-insensitive.
---@param name string
---@param market AmdbMarket|nil
---@return integer|nil itemID
function FeedNames:resolve(name, market)
    if type(name) ~= "string" or market == nil then
        return nil
    end
    return self:index(market)[name:lower()]
end

--- How many names the market's section holds (0 without one).
---@param market AmdbMarket|nil
---@return integer count
function FeedNames:size(market)
    self:index(market)
    return market ~= nil and self.sizes[market] or 0
end

return Module
