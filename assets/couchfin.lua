-- Couchfin control bar for mpv.
-- Opened by `script-binding couchfin/controls` (OK on the remote by default) and driven with the
-- D-pad: Left/Right move, OK presses, Up goes to the timeline (scrub with Left/Right, OK jumps),
-- Back/Down close. It hides by itself after a few seconds unless the video is paused.
-- Also shows a "Skip intro" button (OK presses it) while an intro, recap or credits play.
-- Couchfin listens for the script messages it sends:
--   couchfin-sound <move|select|back>   play an interface sound
--   couchfin-next                       play the next episode now
--   couchfin-no-autoplay                Cancel on the Up next card: no autoplay this time
--   couchfin-thumb <n>                  wants seek preview picture n
--   couchfin-sub-style <scale> <pos>    subtitle size and height were changed
--   couchfin-sound-mode <id>            the Sound panel switched the video's sound mode
--   couchfin-sound-boost <db>           the Sound panel changed the volume boost
--   couchfin-audio-delay <ms>           the Sound panel changed the audio delay (+ = later)
-- and tells it things with `script-message-to couchfin`:
--   set-next <label>                    the next episode
--   set-upnext <on> <autoplay> <secs>   the Up next card during the credits (1/0, 1/0, s)
--   set-segments <json>                 [{kind, start, end}] parts that can be skipped
--   set-trickplay <json>                {count, interval}: seek preview pictures exist
--   set-sound <id> <json> <db> <max> <boost filter>
--                                       the sound mode now, every [{id, label, filter}], the
--                                       volume boost now and its most, and its filter ({db})
--   set-audio-delay <ms> <max> <step>   the audio delay now, its most either way, its step
--   thumb <n> <file> <w> <h>            preview picture n is ready (raw BGRA)

local mp = require "mp"
local assdraw = require "mp.assdraw"

local W, H = 1920, 1080
local HIDE_AFTER = 6
-- the subtitle picker: tracks shown at once in its full-height panel (longer lists scroll)
local PICK_ROWS = 11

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
-- "buttons", "timeline" (scrubbing), "subs" (subtitle size & timing panel), "sound"
-- (sound mode & volume boost panel) or "pick"
-- (the subtitle picker with Bottom and Top columns, when the second subtitle is on)
local zone = "buttons"
local scrub = 0           -- where the timeline cursor is (seconds)
local scrub_presses = 0   -- presses in a row, so holding Left/Right speeds up
local last_scrub = 0
local sub_row = 1
local dual = false        -- Settings → Playback → Second subtitle
local sound_modes = {}    -- [{id, label, filter}] from Couchfin; the first is Off
local sound_now = 1       -- index into sound_modes
local boost, boost_max, boost_filter = 0, 20, nil -- volume boost (dB) and its mpv filter
local delay_ms, delay_max, delay_step = 0, 1000, 25 -- audio delay (ms, + = sound later)
local sound_row = 1
local pick = { list = {}, row = 1, col = 1, first = 1 } -- the picker: "no" then track ids
local trick = nil         -- {count, interval}
local want_thumb = nil    -- the preview picture the cursor wants
local thumb = nil         -- {n, file, w, h}: the last picture Couchfin sent
local thumb_timer = nil
local segments = {}
local skip_overlay = mp.create_osd_overlay("ass-events")
skip_overlay.res_x, skip_overlay.res_y = W, H
local skip_seg = nil      -- index of the segment the Skip button is for
local skip_bound = false
local dismissed = {}
local skip_timer = nil
-- the Skip button (and its hold on OK) goes away after this long, so OK opens the bar again
local SKIP_SHOWN_FOR = 10
-- the Up next card: shown when the credits start (or near the end without credit markers)
local upnext = { on = false, autoplay = true, secs = 10 }
local card = nil          -- {from = playback time it appeared, focus = 1 Play now | 2 Cancel}
local card_cancelled = false
local card_bound = false
local card_overlay = mp.create_osd_overlay("ass-events")
card_overlay.res_x, card_overlay.res_y = W, H
-- without credit markers, the card comes this long before the end
local UP_NEXT_BEFORE_END = 30

-- The interface language: Couchfin sends its translations (English → this language) with
-- set-tr; anything without one stays in English. TF fills in "{}" or "{name}" placeholders in order.
local TR = {}
local function T(s) return TR[s] or s end
-- marks English kept in a table and translated later with T, for the string extractor
local function N_(s) return s end
local function TF(s, ...)
    local out, args, n = T(s), { ... }, 0
    out = out:gsub("{%w*}", function() n = n + 1; return tostring(args[n] or "") end)
    return out
end
mp.register_script_message("set-tr", function(json)
    local m = require("mp.utils").parse_json(json or "")
    if type(m) == "table" then TR = m end
end)

-- titles are plain text: make sure "{", "\\" etc. aren't read as overlay formatting
local function esc(str)
    local ok, out = pcall(mp.command_native, { "escape-ass", str })
    if ok and type(out) == "string" then return out end
    return (str:gsub("\\", "\\\\"):gsub("{", "\\{"))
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
        { id = "back", label = T("Back 10 s"), icon = "rewind" },
        { id = "pause", label = paused and T("Play") or T("Pause"), icon = paused and "play" or "pause" },
        { id = "fwd", label = T("Forward 30 s"), icon = "forward" },
        { id = "subs", label = T("Subtitles"), icon = "subs", group = true },
        { id = "substyle", label = T("Subtitle size, timing & download"), icon = "substyle" },
        { id = "audio", label = T("Audio track"), icon = "audio" },
    }
    if #sound_modes > 1 then
        b[#b + 1] = { id = "sound", label = T("Sound, boost & delay"), icon = "sound",
                      on = sound_now > 1 or boost > 0 or delay_ms ~= 0 }
    end
    if next_label then b[#b + 1] = { id = "next", label = T("Next episode"), icon = "next" } end
    b[#b + 1] = { id = "stop", label = T("Stop"), icon = "stop" }
    return b
end

local function box(a, x0, y0, x1, y1, r, color, alpha)
    a:new_event()
    a:append(string.format("{\\an7\\pos(0,0)\\bord0\\shad0\\1c&H%s&\\1a&H%s&}", color, alpha))
    a:draw_start()
    a:round_rect_cw(x0, y0, x1, y1, r)
    a:draw_stop()
end

-- a filled polygon in screen coordinates
local function poly(a, color, pts)
    a:new_event()
    a:append(string.format("{\\an7\\pos(0,0)\\bord0\\shad0\\1c&H%s&\\1a&H00&}", color))
    a:draw_start()
    a:move_to(pts[1], pts[2])
    for i = 3, #pts, 2 do a:line_to(pts[i], pts[i + 1]) end
    a:draw_stop()
end

-- Icons are drawn as shapes (no font needed), centred on (x, y), about 2*r across.
local ICONS = {}
function ICONS.play(a, x, y, r, c, _)
    poly(a, c, { x - 0.45 * r, y - 0.62 * r, x + 0.65 * r, y, x - 0.45 * r, y + 0.62 * r })
end
function ICONS.pause(a, x, y, r, c, _)
    poly(a, c, { x - 0.5 * r, y - 0.6 * r, x - 0.14 * r, y - 0.6 * r, x - 0.14 * r, y + 0.6 * r, x - 0.5 * r, y + 0.6 * r })
    poly(a, c, { x + 0.14 * r, y - 0.6 * r, x + 0.5 * r, y - 0.6 * r, x + 0.5 * r, y + 0.6 * r, x + 0.14 * r, y + 0.6 * r })
end
function ICONS.rewind(a, x, y, r, c, _)
    poly(a, c, { x + 0.05 * r, y - 0.5 * r, x - 0.65 * r, y, x + 0.05 * r, y + 0.5 * r })
    poly(a, c, { x + 0.7 * r, y - 0.5 * r, x, y, x + 0.7 * r, y + 0.5 * r })
end
function ICONS.forward(a, x, y, r, c, _)
    poly(a, c, { x - 0.05 * r, y - 0.5 * r, x + 0.65 * r, y, x - 0.05 * r, y + 0.5 * r })
    poly(a, c, { x - 0.7 * r, y - 0.5 * r, x, y, x - 0.7 * r, y + 0.5 * r })
end
function ICONS.next(a, x, y, r, c, _)
    poly(a, c, { x - 0.55 * r, y - 0.55 * r, x + 0.3 * r, y, x - 0.55 * r, y + 0.55 * r })
    poly(a, c, { x + 0.35 * r, y - 0.55 * r, x + 0.58 * r, y - 0.55 * r, x + 0.58 * r, y + 0.55 * r, x + 0.35 * r, y + 0.55 * r })
end
function ICONS.stop(a, x, y, r, c, _)
    poly(a, c, { x - 0.48 * r, y - 0.48 * r, x + 0.48 * r, y - 0.48 * r, x + 0.48 * r, y + 0.48 * r, x - 0.48 * r, y + 0.48 * r })
end
function ICONS.subs(a, x, y, r, c, bg)
    -- a speech-bubble-like screen with two subtitle lines cut out
    a:new_event()
    a:append(string.format("{\\an7\\pos(0,0)\\bord0\\shad0\\1c&H%s&}", c))
    a:draw_start()
    a:round_rect_cw(x - 0.7 * r, y - 0.5 * r, x + 0.7 * r, y + 0.5 * r, 0.14 * r)
    a:draw_stop()
    poly(a, bg, { x - 0.48 * r, y + 0.0 * r, x - 0.1 * r, y + 0.0 * r, x - 0.1 * r, y + 0.14 * r, x - 0.48 * r, y + 0.14 * r })
    poly(a, bg, { x + 0.02 * r, y + 0.0 * r, x + 0.48 * r, y + 0.0 * r, x + 0.48 * r, y + 0.14 * r, x + 0.02 * r, y + 0.14 * r })
    poly(a, bg, { x - 0.48 * r, y + 0.24 * r, x + 0.2 * r, y + 0.24 * r, x + 0.2 * r, y + 0.38 * r, x - 0.48 * r, y + 0.38 * r })
end
function ICONS.substyle(a, x, y, r, c, _)
    a:new_event()
    a:append(string.format("{\\an5\\pos(%d,%d)\\fs%d\\bord0\\shad0\\1c&H%s&\\b1}Aa", x, y, math.floor(r * 1.25), c))
end
function ICONS.audio(a, x, y, r, c, _)
    -- speaker plus three rising bars
    poly(a, c, { x - 0.72 * r, y - 0.2 * r, x - 0.45 * r, y - 0.2 * r, x - 0.1 * r, y - 0.55 * r,
                 x - 0.1 * r, y + 0.55 * r, x - 0.45 * r, y + 0.2 * r, x - 0.72 * r, y + 0.2 * r })
    local bars = { { 0.08, 0.18 }, { 0.32, 0.36 }, { 0.56, 0.56 } }
    for _, b in ipairs(bars) do
        local bx, h = x + b[1] * r, b[2] * r
        poly(a, c, { bx, y - h, bx + 0.13 * r, y - h, bx + 0.13 * r, y + h, bx, y + h })
    end
end

function ICONS.sound(a, x, y, r, c, _)
    -- a waveform whose peaks are evened out; a dot underneath while a mode is on
    local hs = { 0.3, 0.55, 0.42, 0.55, 0.3 }
    for i, h in ipairs(hs) do
        local bx = x + (i - 3) * 0.3 * r - 0.07 * r
        poly(a, c, { bx, y - h * r, bx + 0.14 * r, y - h * r, bx + 0.14 * r, y + h * r, bx, y + h * r })
    end
end

local function text(a, x, y, an, size, color, s, bold)
    a:new_event()
    a:append(string.format("{\\an%d\\pos(%d,%d)\\fs%d\\bord0\\shad0\\1c&H%s&\\b%d}", an, x, y, size, color, bold and 1 or 0))
    a:append(s)
end

-- breaks plain text into lines of about `width` characters, escaped for the overlay
local function wrap(str, width)
    local lines, line = {}, ""
    -- Chinese and Japanese have no spaces: a run longer than a line is cut between characters
    local words = {}
    for word in str:gmatch("%S+") do
        while #word > width do
            local cut, n = 0, 0
            for ch in word:gmatch("[%z\1-\127\194-\244][\128-\191]*") do
                if n + #ch > width then break end
                n = n + #ch
                cut = n
            end
            if cut == 0 then break end
            words[#words + 1] = word:sub(1, cut)
            word = word:sub(cut + 1)
        end
        words[#words + 1] = word
    end
    for _, word in ipairs(words) do
        if line ~= "" and #line + 1 + #word > width then
            lines[#lines + 1] = esc(line)
            line = word
        else
            line = (line == "") and word or (line .. " " .. word)
        end
    end
    if line ~= "" then lines[#lines + 1] = esc(line) end
    return table.concat(lines, "\\N")
end

local function count_tracks(kind)
    local n = 0
    for _, t in ipairs(mp.get_property_native("track-list") or {}) do
        if t.type == kind then n = n + 1 end
    end
    return n
end

-- ---------------------------------------------------------------- seek preview pictures
local function hide_thumb()
    mp.commandv("overlay-remove", "0")
end

-- Shows the preview picture above the timeline cursor (window pixels, not OSD units).
local function show_thumb(cx_osd, top_osd)
    -- the picture for this spot hasn't arrived (or never will): show none rather than a wrong one
    if not (thumb and want_thumb and thumb.n == want_thumb) then hide_thumb() return end
    local ow, oh = mp.get_osd_size()
    if not ow or ow == 0 then return end
    local sx, sy = ow / W, oh / H
    local w, h = thumb.w, thumb.h
    local x = math.floor(math.min(math.max(cx_osd * sx - w / 2, 8), ow - w - 8))
    local y = math.floor(top_osd * sy - h - 12)
    if y < 0 then y = 0 end
    mp.commandv("overlay-add", "0", tostring(x), tostring(y), thumb.file, "0", "bgra",
        tostring(w), tostring(h), tostring(w * 4))
end

local function request_thumb()
    if not trick or trick.count < 1 then return end
    local n = math.min(math.floor(scrub / trick.interval), trick.count - 1)
    if n == want_thumb then return end
    want_thumb = n
    -- wait until the cursor rests a moment, so holding Left/Right doesn't queue dozens
    if thumb_timer then thumb_timer:kill() end
    thumb_timer = mp.add_timeout(0.12, function()
        mp.commandv("script-message", "couchfin-thumb", tostring(n))
    end)
end

-- ---------------------------------------------------------------- drawing
local SOUND_ROWS = {
    { id = "mode", label = N_("Sound") },
    { id = "boost", label = N_("Volume boost") },
    { id = "delay", label = N_("Audio delay") },
}
local function sound_value(id)
    if id == "mode" then return sound_modes[sound_now].label end
    if id == "delay" then
        if delay_ms == 0 then return T("Off") end
        local ms = math.abs(delay_ms)
        return delay_ms < 0 and TF("Sound {ms} ms earlier", ms) or TF("Sound {ms} ms later", ms)
    end
    return boost > 0 and string.format("+%d dB", boost) or T("Off")
end

local SUB_ROWS = {
    { id = "size", label = N_("Size") },
    { id = "pos", label = N_("Height") },
    { id = "delay", label = N_("Timing") },
    { id = "find", label = N_("Find subtitles online") },
}

-- Subtitles found online (through the Jellyfin server's subtitle plugins). state is
-- "searching", "list", "downloading", "done" or "error"; msg is what to say for the last three.
local FIND_ROWS = 6
local finder = { state = "searching", items = {}, row = 1, first = 1, msg = "" }

-- a subtitle track's name for the panel
local function track_name(id)
    for _, t in ipairs(mp.get_property_native("track-list") or {}) do
        if t.type == "sub" and t.id == id then
            local name = t.title or t.lang or TF("Track {n}", id)
            if t.title and t.lang and not t.title:find(t.lang, 1, true) then name = t.title end
            return name
        end
    end
    return T("Off")
end

local function sub_value(id)
    if id == "find" then
        return ""
    elseif id == "size" then
        return string.format("%d %%", math.floor(mp.get_property_number("sub-scale", 1) * 100 + 0.5))
    elseif id == "pos" then
        local p = mp.get_property_number("sub-pos", 100)
        if p >= 100 then return T("Bottom") end
        return TF("{percent} higher", 100 - p)
    else
        local d = mp.get_property_number("sub-delay", 0)
        if math.abs(d) < 0.05 then return T("In sync") end
        local s = string.format("%+.1f", d)
        return d > 0 and TF("{seconds} s later", s) or TF("{seconds} s earlier", s)
    end
end

-- The subtitle picker: a see-through panel over the right half of the picture, top to bottom,
-- listing every track with a Bottom and a Top column. The control bar isn't drawn meanwhile, so
-- the subtitles themselves stay in sight and change as you pick.
local function draw_pick(a)
    local px0 = W / 2
    local rh = 70
    local shown = math.min(#pick.list, PICK_ROWS)
    local x0, x1 = px0 + 48, W - 72              -- the rows' left and right edges
    local cb, ct = x1 - 230, x1 - 90             -- the two columns' centres
    local sid = mp.get_property_number("sid")
    local top = mp.get_property_number("secondary-sid")
    -- dark at the right edge, lighter towards the middle of the screen
    local fade = { "C8", "B4", "A0", "8C", "78" }
    for i, alpha in ipairs(fade) do
        box(a, px0 + (i - 1) * 16, 0, px0 + i * 16, H, 0, "17110D", alpha)
    end
    box(a, px0 + #fade * 16, 0, W, H, 0, "17110D", "70")
    -- the header sits below the top subtitle line, which is centred at the very top
    text(a, x0, 124, 4, 38, TEXT, T("Subtitles"), true)
    if #pick.list > shown then
        text(a, x0 + 190, 126, 4, 24, DIM, pick.row .. " / " .. #pick.list, false)
    end
    for c, label in ipairs({ T("Bottom"), T("Top") }) do
        local cx = (c == 1) and cb or ct
        local here = (pick.col == c)
        text(a, cx, 106, 5, 22, here and ACCENT or DIM, (c == 1) and ("▁ " .. T("line")) or ("▔ " .. T("line")), true)
        text(a, cx, 140, 5, 28, here and TEXT or DIM, label, here)
    end
    local y0 = 186
    for k = pick.first, math.min(pick.first + shown - 1, #pick.list) do
        local id = pick.list[k]
        local ry = y0 + (k - pick.first) * rh
        local sel = (k == pick.row)
        if sel then box(a, x0 - 18, ry, x1 + 18, ry + rh - 10, 14, "FFFFFF", "D8") end
        local name = (id == "no") and T("Off") or esc(track_name(id))
        text(a, x0 + 10, ry + (rh - 10) / 2, 4, 30, TEXT, name, sel)
        for c = 1, 2 do
            local cx, cy = (c == 1) and cb or ct, ry + (rh - 10) / 2
            local cur = (c == 1) and sid or top
            local on = (id == "no" and cur == nil) or (id ~= "no" and cur == id)
            local focused = sel and pick.col == c
            if focused then box(a, cx - 26, cy - 26, cx + 26, cy + 26, 26, ACCENT, "00") end
            box(a, cx - 18, cy - 18, cx + 18, cy + 18, 18, focused and "FFFFFF" or TEXT, focused and "00" or "60")
            box(a, cx - 15, cy - 15, cx + 15, cy + 15, 15, focused and ACCENT or "221B16", "00")
            if on then box(a, cx - 9, cy - 9, cx + 9, cy + 9, 9, focused and "FFFFFF" or ACCENT, "00") end
        end
    end
    text(a, (px0 + W) / 2, H - 46, 5, 24, DIM, T("▲ ▼ track    ◀ ▶ Bottom / Top    OK put it there    Back done"), false)
end

-- While the control bar is up, the bottom subtitle line moves above it (it would sit on the
-- buttons otherwise), and goes back when the bar closes. Not in the Aa panel, where you set
-- that height and want to see where it really is, nor in the picker, which hides the bar.
-- Only sub-pos changes, so the height you chose (and Couchfin saves) is untouched.
local LIFTED_POS = 68 -- the subtitle's bottom edge, % of the screen: just above "Up next"
local lifted_from = nil
local function lift_subs()
    local want = is_open and zone ~= "subs" and zone ~= "pick"
    if want and not lifted_from then
        local p = mp.get_property_number("sub-pos", 100)
        if p > LIFTED_POS then
            lifted_from = p
            mp.set_property_number("sub-pos", LIFTED_POS)
        end
    elseif not want and lifted_from then
        mp.set_property_number("sub-pos", lifted_from)
        lifted_from = nil
    end
end

local function render()
    lift_subs()
    if not is_open then
        overlay:remove()
        hide_thumb()
        return
    end
    local a = assdraw.ass_new()
    if zone == "pick" then
        hide_thumb()
        draw_pick(a)
        overlay.data = a.text
        overlay:update()
        return
    end
    -- panel: a soft dark band across the bottom third
    -- fade from clear to dark over 120 px, then a solid-ish band to the bottom
    local steps = { "F0", "E0", "D0", "C0", "B0", "A0", "90", "80", "70", "60", "50", "48" }
    for i, alpha in ipairs(steps) do
        box(a, 0, 580 + (i - 1) * 10, W, 590 + (i - 1) * 10, 0, BG, alpha)
    end
    box(a, 0, 700, W, H, 0, BG, "40")

    -- while scrubbing, the preview picture takes the title's place
    if zone ~= "timeline" then
        local title = mp.get_property("force-media-title") or mp.get_property("media-title") or ""
        text(a, 96, 760, 4, 46, TEXT, esc(title), true)
        if next_label then text(a, W - 96, 760, 6, 28, DIM, esc(TF("Up next: {title}", next_label)), false) end
    end

    -- progress bar with elapsed / remaining time; on the timeline it shows the scrub cursor
    local pos = mp.get_property_number("time-pos", 0)
    local dur = mp.get_property_number("duration", 0)
    local frac = (dur > 0) and math.min(math.max(pos / dur, 0), 1) or 0
    local x0, x1, y = 96, W - 96, 830
    local on_line = (zone == "timeline")
    local th = on_line and 8 or 5
    box(a, x0, y - th, x1, y + th, th, "FFFFFF", "C0")
    if frac > 0 then box(a, x0, y - th, x0 + (x1 - x0) * frac, y + th, th, ACCENT, "00") end
    if on_line and dur > 0 then
        local sx = x0 + (x1 - x0) * math.min(math.max(scrub / dur, 0), 1)
        box(a, sx - 16, y - 16, sx + 16, y + 16, 16, "FFFFFF", "00")
        box(a, sx - 11, y - 11, sx + 11, y + 11, 11, ACCENT, "00")
        -- the time you would jump to, above the cursor (and above the picture, if any)
        local label_y = y - 40
        if thumb and want_thumb and thumb.n == want_thumb then
            local _, oh = mp.get_osd_size()
            if oh and oh > 0 then label_y = y - 40 - thumb.h * H / oh - 12 - 34 end
        end
        local lx = math.min(math.max(sx, x0 + 60), x1 - 60)
        box(a, lx - 78, label_y - 26, lx + 78, label_y + 22, 12, BG, "30")
        text(a, lx, label_y - 2, 5, 34, TEXT, fmt(scrub), true)
        show_thumb(sx, y - 40)
        text(a, W / 2, 1040, 5, 26, DIM, T("◀ ▶ move    OK jump here    ▼ back to the buttons"), false)
    else
        hide_thumb()
        box(a, x0 + (x1 - x0) * frac - 11, y - 11, x0 + (x1 - x0) * frac + 11, y + 11, 11, TEXT, "00")
    end
    text(a, x0, 872, 4, 30, TEXT, fmt(pos), false)
    text(a, x1, 872, 6, 30, DIM, "-" .. fmt(dur - pos), false)

    -- round icon buttons, centred; the focused one shows its name underneath
    local list = buttons()
    if focus > #list then focus = #list end
    local d, gap, group_gap = 92, 26, 70
    local total = 0
    for i, b in ipairs(list) do
        total = total + d + (i > 1 and (b.group and group_gap or gap) or 0)
    end
    local x, cy = (W - total) / 2, 948
    for i, b in ipairs(list) do
        if i > 1 then x = x + (b.group and group_gap or gap) end
        local focused = (i == focus) and zone == "buttons"
        local cx = x + d / 2
        local bg = focused and ACCENT or "3A332E"
        if not on_line then
            box(a, x, cy - d / 2, x + d, cy + d / 2, d / 2, focused and ACCENT or "FFFFFF", focused and "00" or "D0")
            ICONS[b.icon](a, cx, cy, d * 0.34, focused and "FFFFFF" or TEXT, bg)
            if b.on then box(a, cx - 6, cy + d / 2 - 16, cx + 6, cy + d / 2 - 4, 6, focused and "FFFFFF" or ACCENT, "00") end
            if focused then text(a, cx, cy + d / 2 + 30, 5, 28, TEXT, b.label, true) end
        end
        x = x + d
    end

    -- subtitle size & timing panel, above the bar on the right
    if zone == "subs" then
        local px0, py0, pw = W - 96 - 680, 240, 680
        local rh = 92
        box(a, px0, py0, px0 + pw, py0 + 90 + #SUB_ROWS * rh, 22, "221B16", "08")
        text(a, px0 + 36, py0 + 48, 4, 34, TEXT, T("Subtitles"), true)
        for i, r in ipairs(SUB_ROWS) do
            local ry = py0 + 90 + (i - 1) * rh
            local sel = (i == sub_row)
            box(a, px0 + 18, ry, px0 + pw - 18, ry + rh - 12, 14, sel and ACCENT or "FFFFFF", sel and "00" or "E8")
            text(a, px0 + 46, ry + (rh - 12) / 2, 4, 32, sel and "FFFFFF" or TEXT, T(r.label), sel)
            text(a, px0 + pw - 46, ry + (rh - 12) / 2, 6, 32, sel and "FFFFFF" or TEXT,
                r.id == "find" and (T("OK") .. "  ›") or ("◀  " .. sub_value(r.id) .. "  ▶"), sel)
        end
        local hint = T("▲ ▼ choose    ◀ ▶ change    OK done")
        if SUB_ROWS[sub_row].id == "find" then hint = T("Searches through your Jellyfin server") end
        text(a, px0 + pw / 2, py0 + 90 + #SUB_ROWS * rh + 34, 5, 24, DIM, hint, false)
    end

    -- subtitles found online
    if zone == "find" then
        local pw = 1040
        local px0, py0 = W - 96 - pw, 110
        local rh = 92
        local shown = math.min(#finder.items, FIND_ROWS)
        local body = (finder.state == "list") and shown * rh or 2 * rh
        box(a, px0, py0, px0 + pw, py0 + 90 + body + 60, 22, "221B16", "08")
        text(a, px0 + 36, py0 + 48, 4, 34, TEXT, T("Find subtitles"), true)
        if finder.state == "list" and #finder.items > shown then
            text(a, px0 + pw - 36, py0 + 50, 6, 24, DIM, finder.row .. " / " .. #finder.items, false)
        end
        local hint = T("Back done")
        if finder.state == "list" then
            for k = finder.first, math.min(finder.first + shown - 1, #finder.items) do
                local it = finder.items[k]
                local ry = py0 + 90 + (k - finder.first) * rh
                local sel = (k == finder.row)
                box(a, px0 + 18, ry, px0 + pw - 18, ry + rh - 12, 14, sel and ACCENT or "FFFFFF", sel and "00" or "E8")
                text(a, px0 + 46, ry + 26, 4, 30, sel and "FFFFFF" or TEXT, esc(it.label or ""), sel)
                text(a, px0 + 46, ry + 58, 4, 22, sel and "FFFFFF" or DIM, esc(it.detail or ""), false)
            end
            hint = T("▲ ▼ choose    OK download    Back done")
        else
            local say = {
                searching = T("Searching…"),
                downloading = wrap(TF("Downloading {name}…", finder.msg), 56),
                done = wrap("✓  " .. TF("Added and switched on: {name}", finder.msg), 56),
                error = wrap(finder.msg, 56),
            }
            text(a, px0 + 46, py0 + 90 + rh, 4, 30, TEXT, say[finder.state] or "", false)
            if finder.state == "done" or finder.state == "error" then hint = T("OK done") end
        end
        text(a, px0 + pw / 2, py0 + 90 + body + 30, 5, 24, DIM, hint, false)
    end

    -- sound mode & volume boost panel, above the bar on the right
    if zone == "sound" then
        local px0, py0, pw = W - 96 - 680, 240, 680
        local rh = 92
        box(a, px0, py0, px0 + pw, py0 + 90 + #SOUND_ROWS * rh, 22, "221B16", "08")
        text(a, px0 + 36, py0 + 48, 4, 34, TEXT, T("Sound"), true)
        for i, r in ipairs(SOUND_ROWS) do
            local ry = py0 + 90 + (i - 1) * rh
            local sel = (i == sound_row)
            box(a, px0 + 18, ry, px0 + pw - 18, ry + rh - 12, 14, sel and ACCENT or "FFFFFF", sel and "00" or "E8")
            text(a, px0 + 46, ry + (rh - 12) / 2, 4, 32, sel and "FFFFFF" or TEXT, T(r.label), sel)
            text(a, px0 + pw - 46, ry + (rh - 12) / 2, 6, 32, sel and "FFFFFF" or TEXT,
                "◀  " .. sound_value(r.id) .. "  ▶", sel)
        end
        local hint = T("▲ ▼ choose    ◀ ▶ change    OK done")
        if SOUND_ROWS[sound_row].id == "delay" then
            hint = T("Lips move before you hear them? ◀ for sound earlier")
        end
        text(a, px0 + pw / 2, py0 + 90 + #SOUND_ROWS * rh + 34, 5, 24, DIM, hint, false)
    end


    overlay.data = a.text
    overlay:update()
end

-- ---------------------------------------------------------------- Skip intro / credits
local SKIP_LABEL = { Intro = N_("Skip intro"), Recap = N_("Skip recap"), Preview = N_("Skip preview"),
                     Outro = N_("Skip credits"), Commercial = N_("Skip ad") }

local function skip_label(seg)
    if seg.kind == "Outro" and next_label then return T("Next episode") end
    return T(SKIP_LABEL[seg.kind] or N_("Skip"))
end

local function draw_skip()
    local seg = skip_seg and segments[skip_seg]
    if not seg or is_open then
        skip_overlay:remove()
        return
    end
    local a = assdraw.ass_new()
    local label = skip_label(seg)
    local w = 90 + #label * 19
    local x1, y1 = W - 96, H - 120
    box(a, x1 - w, y1 - 78, x1, y1, 39, "FFFFFF", "00")
    text(a, x1 - w / 2, y1 - 39, 5, 36, "17110D", label .. "  ›", true)
    text(a, x1 - w / 2, y1 + 26, 5, 24, TEXT, T("Press OK"), false)
    skip_overlay.data = a.text
    skip_overlay:update()
end

local function do_skip()
    local seg = skip_seg and segments[skip_seg]
    if not seg then return end
    dismissed[skip_seg] = true
    sound("select")
    if seg.kind == "Outro" and next_label then
        mp.commandv("script-message", "couchfin-next")
    else
        mp.commandv("seek", tostring(seg["end"]), "absolute+exact")
    end
end

local function set_skip_binding(on)
    if on == skip_bound then return end
    skip_bound = on
    for _, k in ipairs({ "ENTER", "KP_ENTER" }) do
        if on then
            mp.add_forced_key_binding(k, "couchfin-skip-" .. k, do_skip)
        else
            mp.remove_key_binding("couchfin-skip-" .. k)
        end
    end
end

-- `force` redraws even if the segment didn't change (the bar opened or closed)
local function update_skip(force)
    local t = mp.get_property_number("time-pos")
    local found = nil
    if t then
        for i, seg in ipairs(segments) do
            -- not in the last second, so a skip never lands just before the end of the part
            local card_does_it = seg.kind == "Outro" and next_label and upnext.on
            if not dismissed[i] and not card_does_it and SKIP_LABEL[seg.kind] and t >= seg.start and t < seg["end"] - 1 then
                found = i
                break
            end
        end
    end
    if found == skip_seg and not force then return end
    if found ~= skip_seg then
        if skip_timer then skip_timer:kill() end
        if found then
            local seg_index = found
            skip_timer = mp.add_timeout(SKIP_SHOWN_FOR, function()
                dismissed[seg_index] = true
                update_skip(true)
            end)
        end
    end
    skip_seg = found
    set_skip_binding(found ~= nil and not is_open)
    draw_skip()
end

-- ---------------------------------------------------------------- Up next card
-- When the end credits start: "Up next <episode>", counting down (in playback time, so a
-- pause stops it) to the next episode, with Play now and Cancel. ◀ ▶ choose, OK presses,
-- Back cancels. Cancel lets the credits play and stops autoplay for this episode.

local function card_starts_at()
    for _, seg in ipairs(segments) do
        if seg.kind == "Outro" then return seg.start end
    end
    local dur = mp.get_property_number("duration", 0)
    if dur > 5 * 60 then return dur - UP_NEXT_BEFORE_END end
    return nil
end

local update_card -- forward declaration

local function card_left(t)
    return math.max(0, math.ceil(card.from + upnext.secs - t))
end

local function draw_card()
    if not card or is_open then
        card_overlay:remove()
        return
    end
    local t = mp.get_property_number("time-pos", card.from)
    local a = assdraw.ass_new()
    local x1, y1 = W - 96, H - 110
    local w, h = 640, 250
    local x0, y0 = x1 - w, y1 - h
    box(a, x0, y0, x1, y1, 26, "221B16", "10")
    text(a, x0 + 40, y0 + 52, 4, 26, DIM, T("Up next"), false)
    text(a, x0 + 40, y0 + 98, 4, 36, TEXT, esc(next_label or ""), true)
    local labels = { upnext.autoplay and TF("Play now ({time})", card_left(t)) or T("Play now"), T("Cancel") }
    local bx = x0 + 40
    for i, l in ipairs(labels) do
        local bw = 70 + #l * 15
        local sel = (i == card.focus)
        box(a, bx, y0 + 150, bx + bw, y0 + 214, 32, sel and "FFFFFF" or "FFFFFF", sel and "00" or "D8")
        text(a, bx + bw / 2, y0 + 182, 5, 30, sel and "17110D" or TEXT, l, sel)
        bx = bx + bw + 24
    end
    card_overlay.data = a.text
    card_overlay:update()
end

local function card_play()
    sound("select")
    card = nil
    draw_card()
    mp.commandv("script-message", "couchfin-next")
end

local function card_cancel()
    sound("back")
    card_cancelled = true
    card = nil
    mp.commandv("script-message", "couchfin-no-autoplay")
    update_card(true)
end

local CARD_KEYS = {
    LEFT = function() if card and card.focus ~= 1 then card.focus = 1; sound("move"); draw_card() end end,
    RIGHT = function() if card and card.focus ~= 2 then card.focus = 2; sound("move"); draw_card() end end,
    ENTER = function() if card and card.focus == 2 then card_cancel() else card_play() end end,
    BS = card_cancel,
    ESC = card_cancel,
    GO_BACK = card_cancel,
}
CARD_KEYS.KP_ENTER = CARD_KEYS.ENTER

local function set_card_binding(on)
    if on == card_bound then return end
    card_bound = on
    for k, fn in pairs(CARD_KEYS) do
        if on then
            mp.add_forced_key_binding(k, "couchfin-card-" .. k, fn)
        else
            mp.remove_key_binding("couchfin-card-" .. k)
        end
    end
end

update_card = function(force)
    local t = mp.get_property_number("time-pos")
    local want = upnext.on and next_label and not card_cancelled and t ~= nil
    local at = want and card_starts_at()
    if want and at and t >= at then
        if not card then
            card = { from = t, focus = 1 }
            sound("move")
        elseif upnext.autoplay and card_left(t) <= 0 then
            card_play()
            return
        end
    elseif card and (not want or (at and t < at - 1)) then
        card = nil -- seeked back before the credits, or switched off
    elseif not force then
        return
    end
    set_card_binding(card ~= nil and not is_open)
    draw_card()
end

mp.register_script_message("set-upnext", function(on, auto, secs)
    upnext.on = (on == "1")
    upnext.autoplay = (auto == "1")
    upnext.secs = tonumber(secs) or 10
    update_card(true)
end)

-- ---------------------------------------------------------------- keys
local close, open -- forward declarations

local function arm_hide()
    if hide_timer then hide_timer:kill() end
    hide_timer = mp.add_timeout(HIDE_AFTER, function()
        -- scrubbing or adjusting subtitles keeps the bar up
        if is_open and zone == "buttons" and not mp.get_property_bool("pause") then close(false) end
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

local function scrub_by(dir)
    local dur = mp.get_property_number("duration", 0)
    if dur <= 0 then return end
    local now = mp.get_time()
    scrub_presses = (now - last_scrub < 0.6) and scrub_presses + 1 or 0
    last_scrub = now
    -- 10 s steps, faster while the button is held or pressed quickly
    local step = 10
    if scrub_presses > 24 then step = 120 elseif scrub_presses > 12 then step = 60 elseif scrub_presses > 5 then step = 30 end
    scrub = math.min(math.max(scrub + dir * step, 0), math.max(dur - 1, 0))
    sound("move")
    request_thumb()
    render()
end

local function change_sub(dir)
    local id = SUB_ROWS[sub_row].id
    if id == "find" then return end
    if id == "size" then
        local v = mp.get_property_number("sub-scale", 1) + dir * 0.1
        v = math.min(math.max(v, 0.5), 2.5)
        mp.set_property_number("sub-scale", v)
        -- styled (ASS) subtitles only follow sub-scale with this; their other styling stays
        if mp.get_property("sub-ass-override") == "no" then mp.set_property("sub-ass-override", "scale") end
    elseif id == "pos" then
        local v = mp.get_property_number("sub-pos", 100) - dir * 5
        mp.set_property_number("sub-pos", math.min(math.max(v, 50), 100))
        if mp.get_property("sub-ass-override") == "no" then mp.set_property("sub-ass-override", "scale") end
    else
        mp.set_property_number("sub-delay", mp.get_property_number("sub-delay", 0) + dir * 0.1)
    end
    sound("move")
    if id == "size" or id == "pos" then
        mp.commandv("script-message", "couchfin-sub-style",
            string.format("%.2f", mp.get_property_number("sub-scale", 1)),
            tostring(math.floor(mp.get_property_number("sub-pos", 100))))
    end
    render()
end

-- ◀ ▶ in the Sound panel: the labelled filters are swapped in place (the video keeps playing).
-- The mode's filter always goes first (af pre) and the boost last, or Night mode would level
-- the boost away.
local function change_sound(dir)
    if SOUND_ROWS[sound_row].id == "mode" then
        sound_now = (sound_now - 1 + dir) % #sound_modes + 1
        local m = sound_modes[sound_now]
        mp.commandv("af", "remove", "@cfsound")
        if m.filter ~= "" then mp.commandv("af", "pre", "@cfsound:" .. m.filter) end
        mp.commandv("script-message", "couchfin-sound-mode", m.id)
    elseif SOUND_ROWS[sound_row].id == "delay" then
        local v = math.min(math.max(delay_ms + dir * delay_step, -delay_max), delay_max)
        if v == delay_ms then return end
        delay_ms = v
        mp.set_property_number("audio-delay", delay_ms / 1000)
        mp.commandv("script-message", "couchfin-audio-delay", tostring(delay_ms))
    else
        local v = math.min(math.max(boost + dir, 0), boost_max)
        if v == boost then return end
        boost = v
        mp.commandv("af", "remove", "@cfboost")
        if boost > 0 and boost_filter then
            mp.commandv("af", "add", "@cfboost:" .. boost_filter:gsub("{db}", tostring(boost)))
        end
        mp.commandv("script-message", "couchfin-sound-boost", tostring(boost))
    end
    sound("move")
    render()
end

local function to_zone(z)
    if z == zone then return end
    zone = z
    if z == "timeline" then
        scrub = mp.get_property_number("time-pos", 0)
        scrub_presses = 0
        want_thumb = nil
        request_thumb()
    else
        want_thumb = nil
        hide_thumb()
    end
    sound("move")
    arm_hide()
    render()
end

-- asks Couchfin to search; the answer comes back as set-sub-results
local function find_subs()
    finder.state, finder.items, finder.row, finder.first, finder.msg = "searching", {}, 1, 1, ""
    mp.commandv("script-message", "couchfin-sub-search")
    if zone == "find" then render() else to_zone("find") end
end

local function find_move(d)
    if finder.state ~= "list" then return end
    local r = math.min(math.max(finder.row + d, 1), #finder.items)
    if r == finder.row then return end
    finder.row = r
    if r < finder.first then finder.first = r end
    if r > finder.first + FIND_ROWS - 1 then finder.first = r - FIND_ROWS + 1 end
    sound("move")
    render()
end

local function find_press()
    if finder.state == "list" then
        local it = finder.items[finder.row]
        if not it then return end
        sound("select")
        finder.state, finder.msg = "downloading", it.label or ""
        mp.commandv("script-message", "couchfin-sub-download", it.id)
        render()
    elseif finder.state == "done" or finder.state == "error" then
        sound("select")
        to_zone("buttons")
    end
end

mp.register_script_message("set-sub-results", function(json)
    local r = require("mp.utils").parse_json(json or "")
    if type(r) ~= "table" then return end
    if r.items then
        finder.state, finder.items, finder.row, finder.first = "list", r.items, 1, 1
        if #r.items == 0 then finder.state, finder.msg = "error", T("Nothing found.") end
    elseif r.done then
        finder.state, finder.msg = "done", r.done
    else
        finder.state, finder.msg = "error", r.error or T("Something went wrong.")
    end
    if is_open and zone == "find" then
        render()
    elseif r.done then
        mp.osd_message(TF("Subtitles added: {name}", r.done), 3)
    end
end)

-- the subtitle picker: which track goes on the bottom line and which on top
local function open_pick()
    pick.list = { "no" }
    for _, t in ipairs(mp.get_property_native("track-list") or {}) do
        if t.type == "sub" then pick.list[#pick.list + 1] = t.id end
    end
    local sid = mp.get_property_number("sid")
    pick.row, pick.col, pick.first = 1, 1, 1
    for k, id in ipairs(pick.list) do if id == sid then pick.row = k end end
    if pick.row > 8 then pick.first = pick.row - 7 end
    to_zone("pick")
end

local function pick_move(d)
    local r = math.min(math.max(pick.row + d, 1), #pick.list)
    if r == pick.row then return end
    pick.row = r
    if r < pick.first then pick.first = r end
    if r > pick.first + PICK_ROWS - 1 then pick.first = r - PICK_ROWS + 1 end
    sound("move")
    render()
end

-- puts the focused track on the focused line; if it was on the other line, they swap
local function pick_set()
    local id = pick.list[pick.row]
    local sid = mp.get_property_number("sid") or "no"
    local top = mp.get_property_number("secondary-sid") or "no"
    if pick.col == 1 then
        if id ~= "no" and top == id then top = sid end
        sid = id
    else
        if id ~= "no" and sid == id then sid = top end
        top = id
    end
    -- one track can't be on both lines, even for a moment: clear the top first
    mp.set_property("secondary-sid", "no")
    mp.set_property("sid", tostring(sid))
    mp.set_property("secondary-sid", tostring(top))
    sound("select")
    render()
end

-- the subtitle menu: the picker with the second subtitle on, else mpv's own track menu
local function subtitles_menu()
    if count_tracks("sub") == 0 then
        -- nothing to pick: offer to find some
        if not is_open then open() end
        sub_row = #SUB_ROWS
        find_subs()
    elseif dual then
        if not is_open then open() end
        open_pick()
    else
        if is_open then close(true) end
        mp.command("script-binding select/select-sid")
    end
end

local function press()
    if zone == "timeline" then
        sound("select")
        mp.commandv("seek", tostring(scrub), "absolute")
        to_zone("buttons")
        return
    elseif zone == "subs" and SUB_ROWS[sub_row].id == "find" then
        sound("select")
        find_subs()
        return
    elseif zone == "find" then
        find_press()
        return
    elseif zone == "subs" or zone == "sound" then
        sound("select")
        to_zone("buttons")
        return
    elseif zone == "pick" then
        pick_set()
        return
    end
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
        subtitles_menu()
        return
    elseif id == "substyle" then
        sub_row = 1
        to_zone("subs")
        return
    elseif id == "audio" then
        close(true)
        mp.command("script-binding select/select-aid")
        return
    elseif id == "sound" then
        sound_row = 1
        to_zone("sound")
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

local function back()
    if zone == "pick" then
        close(false) -- the picker is usually opened straight from ▲, not from the bar
    elseif zone == "find" and finder.state ~= "done" then
        to_zone("subs")
    elseif zone ~= "buttons" then
        to_zone("buttons")
    else
        close(false)
    end
end

local KEYS = {
    LEFT = function()
        if zone == "timeline" then scrub_by(-1) elseif zone == "subs" then change_sub(-1)
        elseif zone == "sound" then change_sound(-1)
        elseif zone == "pick" then
            if pick.col ~= 1 then pick.col = 1; sound("move"); render() end
        else move(-1) end
    end,
    RIGHT = function()
        if zone == "timeline" then scrub_by(1) elseif zone == "subs" then change_sub(1)
        elseif zone == "sound" then change_sound(1)
        elseif zone == "pick" then
            if pick.col ~= 2 then pick.col = 2; sound("move"); render() end
        else move(1) end
    end,
    ENTER = press,
    KP_ENTER = press,
    SPACE = press,
    UP = function()
        if zone == "buttons" then
            if mp.get_property_number("duration", 0) > 0 then to_zone("timeline") else close(false) end
        elseif zone == "pick" then
            pick_move(-1)
        elseif zone == "find" then
            find_move(-1)
        elseif zone == "subs" and sub_row > 1 then
            sub_row = sub_row - 1
            sound("move")
            render()
        elseif zone == "sound" and sound_row > 1 then
            sound_row = sound_row - 1
            sound("move")
            render()
        end
    end,
    DOWN = function()
        if zone == "timeline" then
            to_zone("buttons")
        elseif zone == "pick" then
            pick_move(1)
        elseif zone == "find" then
            find_move(1)
        elseif zone == "subs" then
            if sub_row < #SUB_ROWS then
                sub_row = sub_row + 1
                sound("move")
                render()
            end
        elseif zone == "sound" then
            if sound_row < #SOUND_ROWS then
                sound_row = sound_row + 1
                sound("move")
                render()
            end
        else
            close(false)
        end
    end,
    ESC = back,
    BS = back,
    GO_BACK = back,
}

close = function(silent)
    if not is_open then return end
    is_open = false
    zone = "buttons"
    if not silent then sound("back") end
    for k in pairs(KEYS) do mp.remove_key_binding("couchfin-bar-" .. k) end
    if refresh_timer then refresh_timer:kill() end
    if hide_timer then hide_timer:kill() end
    render()
    update_skip(true)
    update_card(true)
end

open = function()
    if is_open then return end
    is_open = true
    zone = "buttons"
    focus = 2 -- Play/Pause
    sound("select")
    set_skip_binding(false)
    skip_overlay:remove()
    set_card_binding(false)
    card_overlay:remove()
    for k, fn in pairs(KEYS) do
        mp.add_forced_key_binding(k, "couchfin-bar-" .. k, fn, { repeatable = (k == "LEFT" or k == "RIGHT") })
    end
    refresh_timer = mp.add_periodic_timer(0.5, render)
    arm_hide()
    render()
end

mp.add_key_binding(nil, "subtitles", function() subtitles_menu() end)

mp.register_script_message("set-sound", function(cur, json, db, most, filter)
    local list = require("mp.utils").parse_json(json or "")
    if type(list) ~= "table" then return end
    sound_modes, sound_now = list, 1
    boost, boost_max, boost_filter = tonumber(db) or 0, tonumber(most) or 20, filter
    for i, m in ipairs(list) do
        if m.id == cur then sound_now = i end
    end
    render()
end)

mp.register_script_message("set-audio-delay", function(ms, most, step)
    delay_ms = tonumber(ms) or 0
    delay_max, delay_step = tonumber(most) or 1000, tonumber(step) or 25
    render()
end)

mp.register_script_message("set-dual", function(on)
    dual = (on == "1")
end)

mp.add_key_binding(nil, "controls", function()
    if is_open then close(false) else open() end
end)

mp.register_script_message("set-next", function(label)
    next_label = (label ~= "" and label) or nil
    render()
    draw_skip()
end)

mp.register_script_message("set-segments", function(json)
    local ok, list = pcall(require("mp.utils").parse_json, json)
    segments = (ok and type(list) == "table") and list or {}
    dismissed = {}
    update_skip(true)
end)

mp.register_script_message("set-trickplay", function(json)
    local ok, t = pcall(require("mp.utils").parse_json, json)
    if ok and type(t) == "table" and (t.interval or 0) > 0 then trick = t end
end)

mp.register_script_message("thumb", function(n, file, w, h)
    thumb = { n = tonumber(n), file = file, w = tonumber(w), h = tonumber(h) }
    if is_open and zone == "timeline" then render() end
end)

-- Subtitles without their own styling (SRT, WebVTT) are drawn in a font for the track's
-- language: Chinese and Japanese share characters but draw many of them differently, and a
-- font picked glyph by glyph doesn't know the language. (Styled .ass files keep their fonts.)
local CJK_FONT = { chi = "SC", zho = "SC", zh = "SC", jpn = "JP", ja = "JP", kor = "KR", ko = "KR" }
local base_sub_font = mp.get_property("sub-font")
mp.observe_property("current-tracks/sub", "native", function(_, t)
    local lang = t and (t.lang or ""):lower() or ""
    local region = CJK_FONT[lang] or CJK_FONT[lang:match("^(%a+)") or ""]
    local hint = ((t and t.title or "") .. " " .. (t and t["external-filename"] or "")):lower()
    if region == "SC" and (lang:find("hant") or lang:find("tw") or lang:find("hk")
        or hint:find("繁") or hint:find("cht") or hint:find("zht") or hint:find("traditional")
        or hint:find("hant")) then
        region = "TC"
    end
    mp.set_property("sub-font", region and ("Noto Sans CJK " .. region) or base_sub_font)
end)

mp.observe_property("time-pos", "number", function()
    if #segments > 0 then update_skip() end
    if upnext.on and next_label then update_card() end
end)

mp.observe_property("pause", "bool", function(_, paused)
    if is_open then
        render()
        if not paused then arm_hide() end
    end
end)
