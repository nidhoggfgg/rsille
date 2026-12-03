-- Frame header in network byte order: width/height (u16), position/duration in ms (u32).
local function milliseconds(seconds)
    local n = math.floor(math.min(4294967295, math.max(0, seconds * 1000)))
    return string.char(math.floor(n / 16777216), math.floor(n / 65536) % 256,
        math.floor(n / 256) % 256, n % 256)
end
local previous_time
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
    previous_time = nil
end)

-- A paused seek or filter change can replace the image at the same timestamp.
mp.register_event("video-reconfig", function() previous_time = nil end)
mp.add_periodic_timer(1 / 15, function()
    if not visible then return end
    local time = mp.get_property_number("time-pos")
    if not time or time == previous_time then return end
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
        io.stdout:write(frame.data:sub(1, row * h))
    else
        for y = 0, h - 1 do
            local offset = y * frame.stride
            io.stdout:write(frame.data:sub(offset + 1, offset + row))
        end
    end
    io.stdout:flush()
    previous_time = time
end)
