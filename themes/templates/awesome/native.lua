-- Native awesome appearance: awesome's stock "default" theme, including its
-- wallpaper, for both modes.
local gfs = require("gears.filesystem")
return dofile(gfs.get_themes_dir() .. "default/theme.lua")
