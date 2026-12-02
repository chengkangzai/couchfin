-- Couchfin control bar for mpv.
-- Opened by `script-binding couchfin/controls` (OK on the remote by default) and driven with the
-- D-pad: Left/Right move, OK presses, Back/Up/Down close. It hides by itself after a few seconds
-- unless the video is paused. Couchfin listens for the script messages it sends:
--   couchfin-sound <move|select|back>   play an interface sound
--   couchfin-next                       play the next episode now
-- and tells it about the next episode with `script-message-to couchfin set-next <label>`.

local mp = require "mp"
local assdraw = require "mp.assdraw"

local W, H = 1920, 1080
local HIDE_AFTER = 6

local ACCENT = "FFA658" -- #58a6ff in ASS (BGR)
local TEXT = "F3EDE6"   -- #e6edf3
local DIM = "9E948B"    -- #8b949e
local BG = "17110D"     -- #0d1117

local overlay = mp.create_osd_overlay("ass-events")
overlay.res_x, overlay.res_y = W, H

local is_open = false
local focus = 2
local next_label = nil
local refresh_timer, hide_timer

-- character count that works on LuaJIT (no utf8 library there)
local function ulen(s)
    local _, n = s:gsub("[^\128-\191]", "")
    return n
end

local function sound(name)
    mp.commandv("script-message", "couchfin-sound", name)
end

local function fmt(t)
    if not t or t < 0 then return "0:00" end
    t = math.floor(t)
    local h, m, s = math.floor(t / 3600), math.floor(t / 60) % 60, t % 60
    if h > 0 then return string.format("%d:%02d:%02d", h, m, s) end
    return string.format("%d:%02d", m, s)
end

local function buttons()
    local paused = mp.get_property_bool("pause")
    local b = {
        { id = "back", label = "« 10 s" },
        { id = "pause", label = paused and "▶  Play" or "❚❚  Pause" },
        { id = "fwd", label = "30 s »" },
        { id = "subs", label = "Subtitles" },
        { id = "audio", label = "Audio" },
    }
    if next_label then b[#b + 1] = { id = "next", label = "Next episode" } end
    b[#b + 1] = { id = "stop", label = "Stop" }
    return b
end

local function box(a, x0, y0, x1, y1, r, color, alpha)
    a:new_event()
    a:append(string.format("{\\an7\\pos(0,0)\\bord0\\shad0\\1c&H%s&\\1a&H%s&}", color, alpha))
    a:draw_start()
    a:round_rect_cw(x0, y0, x1, y1, r)
    a:draw_stop()
end

local function text(a, x, y, an, size, color, s, bold)
    a:new_event()
    a:append(string.format("{\\an%d\\pos(%d,%d)\\fs%d\\bord0\\shad0\\1c&H%s&\\b%d}", an, x, y, size, color, bold and 1 or 0))
    a:append(s)
end

local function count_tracks(kind)
    local n = 0
    for _, t in ipairs(mp.get_property_native("track-list") or {}) do
        if t.type == kind then n = n + 1 end
    end
    return n
end

local function render()
    if not is_open then
        overlay:remove()
        return
    end
    local a = assdraw.ass_new()
    -- panel: a soft dark band across the bottom third
    -- fade from clear to dark over 120 px, then a solid-ish band to the bottom
    local steps = { "F0", "E0", "D0", "C0", "B0", "A0", "90", "80", "70", "60", "50", "48" }
    for i, alpha in ipairs(steps) do
        box(a, 0, 580 + (i - 1) * 10, W, 590 + (i - 1) * 10, 0, BG, alpha)
    end
    box(a, 0, 700, W, H, 0, BG, "40")

    local title = mp.get_property("force-media-title") or mp.get_property("media-title") or ""
    text(a, 96, 760, 4, 46, TEXT, title, true)
    if next_label then text(a, W - 96, 760, 6, 28, DIM, "Up next: " .. next_label, false) end

    -- progress bar with elapsed / remaining time
    local pos = mp.get_property_number("time-pos", 0)
    local dur = mp.get_property_number("duration", 0)
    local frac = (dur > 0) and math.min(math.max(pos / dur, 0), 1) or 0
    local x0, x1, y = 96, W - 96, 830
    box(a, x0, y - 5, x1, y + 5, 5, "FFFFFF", "C0")
    if frac > 0 then box(a, x0, y - 5, x0 + (x1 - x0) * frac, y + 5, 5, ACCENT, "00") end
    box(a, x0 + (x1 - x0) * frac - 11, y - 11, x0 + (x1 - x0) * frac + 11, y + 11, 11, TEXT, "00")
    text(a, x0, 872, 4, 30, TEXT, fmt(pos), false)
    text(a, x1, 872, 6, 30, DIM, "-" .. fmt(dur - pos), false)

    -- buttons, centred
    local list = buttons()
    if focus > #list then focus = #list end
    local size, padx, gap, h = 32, 34, 22, 72
    local widths, total = {}, 0
    for i, b in ipairs(list) do
        widths[i] = math.floor(ulen(b.label) * size * 0.56) + padx * 2
        total = total + widths[i] + (i > 1 and gap or 0)
    end
    local x, top = (W - total) / 2, 940
    for i, b in ipairs(list) do
        local focused = (i == focus)
        box(a, x, top, x + widths[i], top + h, h / 2, focused and ACCENT or "FFFFFF", focused and "00" or "D8")
        text(a, x + widths[i] / 2, top + h / 2, 5, size, focused and "FFFFFF" or TEXT, b.label, focused)
        x = x + widths[i] + gap
    end

    overlay.data = a.text
    overlay:update()
end

local close -- forward declaration

local function arm_hide()
    if hide_timer then hide_timer:kill() end
    hide_timer = mp.add_timeout(HIDE_AFTER, function()
        if is_open and not mp.get_property_bool("pause") then close(false) end
    end)
end

local function move(d)
    local n = #buttons()
    local f = math.min(math.max(focus + d, 1), n)
    if f ~= focus then
        focus = f
        sound("move")
    end
    arm_hide()
    render()
end

local function press()
    local id = buttons()[focus].id
    sound("select")
    arm_hide()
    if id == "back" then
        mp.commandv("seek", -10)
    elseif id == "fwd" then
        mp.commandv("seek", 30)
    elseif id == "pause" then
        mp.commandv("cycle", "pause")
    elseif id == "subs" then
        close(true)
        if count_tracks("sub") == 0 then
            mp.osd_message("No subtitles in this video", 2)
        else
            mp.command("script-binding select/select-sid")
        end
        return
    elseif id == "audio" then
        close(true)
        mp.command("script-binding select/select-aid")
        return
    elseif id == "next" then
        close(true)
        mp.commandv("script-message", "couchfin-next")
        return
    elseif id == "stop" then
        close(true)
        mp.command("quit")
        return
    end
    render()
end

local KEYS = {
    LEFT = function() move(-1) end,
    RIGHT = function() move(1) end,
    ENTER = press,
    KP_ENTER = press,
    SPACE = press,
    UP = function() close(false) end,
    DOWN = function() close(false) end,
    ESC = function() close(false) end,
    BS = function() close(false) end,
    GO_BACK = function() close(false) end,
}

close = function(silent)
    if not is_open then return end
    is_open = false
    if not silent then sound("back") end
    for k in pairs(KEYS) do mp.remove_key_binding("couchfin-bar-" .. k) end
    if refresh_timer then refresh_timer:kill() end
    if hide_timer then hide_timer:kill() end
    render()
end

local function open()
    if is_open then return end
    is_open = true
    focus = 2 -- Play/Pause
    sound("select")
    for k, fn in pairs(KEYS) do
        mp.add_forced_key_binding(k, "couchfin-bar-" .. k, fn, { repeatable = (k == "LEFT" or k == "RIGHT") })
    end
    refresh_timer = mp.add_periodic_timer(0.5, render)
    arm_hide()
    render()
end

mp.add_key_binding(nil, "controls", function()
    if is_open then close(false) else open() end
end)

mp.register_script_message("set-next", function(label)
    next_label = (label ~= "" and label) or nil
    render()
end)

mp.observe_property("pause", "bool", function(_, paused)
    if is_open then
        render()
        if not paused then arm_hide() end
    end
end)
