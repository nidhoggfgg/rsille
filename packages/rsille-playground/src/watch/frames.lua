-- Frame header in network byte order: width/height (u16), position/duration in ms (u32).
local function milliseconds(seconds)
    local n = math.floor(math.min(4294967295, math.max(0, seconds * 1000)))
    return string.char(math.floor(n / 16777216), math.floor(n / 65536) % 256,
        math.floor(n / 256) % 256, n % 256)
end
local previous_slot
local width = 320
local visible = true

mp.register_script_message("rsille-watch-size", function(value)
    local requested = tonumber(value)
    if not requested or requested < 0 or requested > 960 then return end
    visible = requested > 0
    if visible and width ~= requested then
        local filter = string.format("lavfi=[scale=%d:%d:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1]",
            requested, requested * 9 / 16)
        mp.commandv("vf", "set", filter)
        width = requested
    end
    previous_slot = nil
end)

-- Use media timestamps so 24/25/30 fps sources keep their own cadence and
-- high-rate sources contribute at most one picture per 1/30 second of video.
local function capture(time)
    if not visible or not time then return end
    -- Filtered timestamps can be rounded down to millisecond precision.
    local slot = math.floor((time + 0.001) * 30)
    if slot == previous_slot then return end
    local frame = mp.command_native({"screenshot-raw", "video", "rgba"})
    if not frame then return end

    local w, h = frame.w, frame.h
    local row = w * 4
    if w * h > 960 * 540 or frame.stride < row then
        mp.commandv("quit", 2)
        return
    end
    io.stdout:write(string.char(math.floor(w / 256), w % 256, math.floor(h / 256), h % 256))
    local duration = mp.get_property_native("seekable") and mp.get_property_number("duration") or 0
    io.stdout:write(milliseconds(time), milliseconds(duration))
    if frame.stride == row then
        local len = row * h
        io.stdout:write(#frame.data == len and frame.data or frame.data:sub(1, len))
    else
        for y = 0, h - 1 do
            local offset = y * frame.stride
            io.stdout:write(frame.data:sub(offset + 1, offset + row))
        end
    end
    io.stdout:flush()
    previous_slot = slot
end

mp.observe_property("time-pos", "number", function(_, time) capture(time) end)
-- Reconfiguration and paused seeks can replace pixels at the same timestamp.
-- Retry on idle ticks until the new image is available, including after unfolding.
mp.register_event("video-reconfig", function() previous_slot = nil end)
mp.register_event("playback-restart", function() previous_slot = nil end)
mp.add_periodic_timer(0.1, function()
    if visible and not previous_slot then capture(mp.get_property_number("time-pos")) end
end)
