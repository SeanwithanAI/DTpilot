--[[
dtpilot: an "Autopilot" panel in darktable's lighttable and darkroom.

Runs `dtpilot autopilot` on the selected RAW photos and puts each result on a new duplicate, so the
photo's own edit is never touched. Works with darktable 5.6.2 only: with any other version the panel
says so and does nothing. Install: see plugins/darktable/README.md.

License: GPL-3.0-or-later
]]

local dt = require "darktable"

local M = { running = false }

local SUPPORTED = "5.6.2"
local SCRIPT = "dtpilot"
local OS = dt.configuration.running_os
local WINDOWS = OS == "windows"
local HOME = os.getenv(WINDOWS and "USERPROFILE" or "HOME") or ""
-- Where dtpilot keeps its files, and the program itself.
local DATA = WINDOWS and (os.getenv("LOCALAPPDATA") or HOME):gsub("\\", "/") .. "/dtpilot"
  or HOME .. "/.local/share/dtpilot"
local PROGRAM = WINDOWS and DATA .. "/dtpilot.exe" or OS == "macos" and DATA .. "/dtpilot"
  or HOME .. "/.cargo/bin/dtpilot"

M.supported = dt.configuration.version == SUPPORTED

-- The AIs of the menu: what `--ai` gets, and what the owner is told.
local AIS = {
  { flag = "none", label = "none (AI is off)" },
  { flag = "ollama", label = "gemma (on this computer)",
    note = "AI: gemma, on this computer. It gets small previews of\n%s.\nNothing is sent to the internet." },
  { flag = "claude-code", label = "Claude, your plan (internet)",
    note = "AI: Claude, over the internet.\nSends Anthropic small previews without metadata of\n%s." },
  { flag = "claude", label = "Claude, paid API (internet)",
    note = "AI: Claude, over the internet, billed to your API account.\nSends Anthropic small previews without metadata of\n%s." },
  { flag = "hermes", label = "Hermes Agent (your server)",
    note = "AI: your Hermes Agent. Sends the address above small\npreviews without metadata of\n%s.\nHermes passes them on to the model it uses.",
    key = "Hermes key", from = "API_SERVER_KEY on the Hermes server" },
  { flag = "openai", label = "OpenAI, paid API (internet)",
    note = "AI: OpenAI, over the internet, billed to your API account.\nSends OpenAI small previews without metadata of\n%s.",
    key = "OpenAI key", from = "an API key from platform.openai.com" },
  { flag = "gemini", label = "Google Gemini, API (internet)",
    note = "AI: Gemini, over the internet.\nSends Google small previews without metadata of\n%s.\n"
      .. "With a free key, Google may use them to improve its\nproducts and people there may see them.",
    key = "Gemini key", from = "an API key from aistudio.google.com" },
}
local AI_NONE, AI_HERMES = 1, 5

local LOOK_NONE, LOOK_LIGHT, LOOK_AI = 1, 2, 3
local LOOKS = {
  "none (this computer, no AI)",
  "by light (this computer, no AI)",
  "by scene (uses the AI below)",
}

--- These words as one command for the system's shell. cmd.exe drops the outermost pair of quotes.
local function command_line(...)
  local words = {}
  for i, word in ipairs({ ... }) do
    word = tostring(word)
    if WINDOWS then
      -- No Windows path has a quote in it, and inside quotes only % is still special.
      if word:find('["%%\r\n]') then error("cannot use this path: " .. word, 0) end
      words[i] = '"' .. word .. '"'
    else
      words[i] = "'" .. word:gsub("'", "'\\''") .. "'"
    end
  end
  local line = table.concat(words, " ")
  return WINDOWS and '"' .. line .. '"' or line
end

local function exists(path)
  local file = io.open(path, "r")
  if file then file:close() end
  return file ~= nil
end

local function read_all(path)
  local file = io.open(path, "r")
  if not file then return "" end
  local text = file:read("a") or ""
  file:close()
  return text
end

--- The private file with the key for one of the AIS.
local function key_file(ai) return DATA .. "/" .. AIS[ai].flag .. "-key" end

local function setting(name)
  local value = dt.preferences.read(SCRIPT, name, "string") or ""
  return (value:gsub("^~", (HOME:gsub("%%", "%%%%"))))
end

--- Saves the key for one of the AIS in a file only its owner can read: never in darktable's settings, on a
--- command line or in a log.
function M.save_key(ai, key)
  local made = dt.control.execute(command_line(setting("program"), "key-file", key_file(ai)))
  local file = made == 0 and io.open(key_file(ai), "w")
  if not file then error("cannot save the key in " .. key_file(ai), 0) end
  file:write(key, "\n")
  file:close()
end

--- The look references of a folder and its subfolders, sorted by path.
function M.references(folder)
  local found = {}
  if folder == "" or not exists(setting("program")) then return found end
  local list = io.popen(command_line(setting("program"), "looks", folder))
  if not list then return found end
  for line in list:lines() do
    found[#found + 1] = line:match("^look: ([^\r]+)")
  end
  list:close()
  return found
end

--- What a run with these options does and sends, in plain words.
-- options: look (1 none, 2 by light, 3 by scene, 4… a reference), review, ai (index of AIS)
function M.describe(options)
  local own = exists(setting("taste")) and "Your usual edit" or "A standard edit (no taste file yet)"
  local lines = { options.look == LOOK_NONE and own .. " with a gentle color harmony,\nunder a minute a photo."
    or own .. ", then as close to the look as it gets:\nabout 1.5 to 3 minutes a photo,\nor 6 if it is far from the look." }
  if options.look == LOOK_AI or options.review then
    local sent = options.look == LOOK_AI and "the selected photos and your look references"
      or "the selected photos"
    lines[2] = options.ai == AI_NONE and "This needs an AI: pick one above. AI is off until then."
      or AIS[options.ai].note:format(sent)
  else
    lines[2] = "No AI. Everything runs on this computer."
  end
  return table.concat(lines, "\n")
end

--- What versions for a feeling send with this AI, and where, in plain words.
function M.describe_feeling(ai)
  if ai == AI_NONE then
    return "Versions for a feeling need an AI: pick one above.\nAI is off until then, and nothing is sent."
  end
  return AIS[ai].note:format("the selected photo, its measured brightness and\ncolor, and the feeling you type")
end

--- The arguments that name this AI, its address and its key file.
local function ai_arguments(ai)
  local args = { "--ai", AIS[ai].flag }
  if ai == AI_HERMES then
    args[#args + 1] = "--ai-url"
    args[#args + 1] = setting("hermes_url")
  end
  if AIS[ai].key then
    args[#args + 1] = "--ai-key-file"
    args[#args + 1] = key_file(ai)
  end
  return args
end

--- The arguments of `dtpilot` for one folder of photos.
function M.arguments(folder, names, out, options, used_styles)
  local args = { "autopilot", folder, "--out", out, "--beside-darktable" }
  local function add(...)
    for _, value in ipairs({ ... }) do args[#args + 1] = value end
  end
  if exists(setting("taste")) then add("--taste", setting("taste")) end
  for _, name in ipairs(names) do add("--only=" .. name) end
  if used_styles then add("--styles", used_styles) end
  if setting("styles") ~= "" then add("--styles", setting("styles")) end
  if options.look == LOOK_LIGHT or options.look == LOOK_AI then
    add("--looks", setting("looks"))
  elseif options.look > LOOK_AI then
    add("--look", options.reference)
  end
  if options.look ~= LOOK_NONE then add("--look-closest") end
  if options.review then add("--review") end
  if options.look == LOOK_AI or options.review then
    add(table.unpack(ai_arguments(options.ai)))
  end
  return args
end

--- The selected photos as one list per folder. A RAW selected twice (a duplicate) runs once.
local function by_folder(images)
  local folders, seen = {}, {}
  for _, image in ipairs(images) do
    local path = image.path .. "/" .. image.filename
    if not seen[path] then
      seen[path] = true
      local group = folders[image.path]
      if not group then
        group = { path = image.path, images = {}, names = {} }
        folders[image.path] = group
        folders[#folders + 1] = group
      end
      group.images[#group.images + 1] = image
      group.names[#group.names + 1] = image.filename
    end
  end
  return folders
end

-- With "by light" and an AI review, `--looks --ai` would let the AI pick the look too.
local function problem(images, options)
  if not M.supported then
    return "dtpilot does not support darktable " .. dt.configuration.version
      .. " (only " .. SUPPORTED .. "). Nothing was changed."
  end
  if M.running then return "dtpilot is still running" end
  if #images == 0 then return "select at least one RAW photo first" end
  if not exists(setting("program")) then
    return "dtpilot was not found at " .. setting("program") .. " (preferences, Lua options)"
  end
  local asks = options.look == LOOK_AI or options.review or options.feeling
  if asks and options.ai == AI_NONE then
    return "AI is off: pick an AI in the dtpilot panel first"
  end
  if asks and AIS[options.ai].key and not exists(key_file(options.ai)) then
    return "type your " .. AIS[options.ai].key .. " in the dtpilot panel first (" .. AIS[options.ai].from .. ")"
  end
  if options.look == LOOK_LIGHT and options.review then
    return "choose the look by scene, or turn the AI review off: with a review the AI picks the look too"
  end
  if (options.look == LOOK_LIGHT or options.look == LOOK_AI) and #M.references(setting("looks")) == 0 then
    return "no look references in " .. setting("looks") .. " (preferences, Lua options)"
  end
end

local jobs = 0

--- Runs dtpilot (or PROGRAM) with these arguments, its output in OUT.log. Returns whether it succeeded.
--- `dtpilot job` starts it, makes the folder of OUT, and stops it when there is a file OUT.stop.
local function launch(arguments, out, state, program)
  local lines = { "dtpilot job 1", "out=" .. out, "program=" .. (program or setting("program")) }
  for _, word in ipairs(arguments) do lines[#lines + 1] = "arg=" .. word end
  for _, line in ipairs(lines) do
    if line:find("[\r\n]") then error("cannot use a name with a line break: " .. line, 0) end
  end
  jobs = jobs + 1
  local path = dt.configuration.tmp_dir .. "/dtpilot-" .. os.time() .. "-" .. jobs .. ".job"
  local file = io.open(path, "wb")
  if not file then error("cannot write " .. path, 0) end
  file:write(table.concat(lines, "\n"), "\n")
  file:close()
  state.stop_file = out .. ".stop"
  local status = dt.control.execute(command_line(setting("program"), "job", path))
  state.stop_file = nil
  os.remove(path)
  return status == 0
end

--- Exports the styles the owner's edits use from darktable into a folder of dtpilot's: darktable
--- keeps styles in its database, which dtpilot does not read. Returns the folder.
local function export_used_styles()
  local folder = setting("runs") .. "/used-styles"
  local taste = read_all(setting("taste"))
  if dt.control.execute(command_line(setting("program"), "make-folder", folder)) ~= 0 then
    error("cannot create " .. folder, 0)
  end
  for _, style in ipairs(dt.styles) do
    local name = '"' .. style.name:gsub('[\\"]', "\\%0") .. '"'
    if taste:find('"style": ' .. name, 1, true) or taste:find('"style":' .. name, 1, true) then
      dt.styles.export(style, folder, true)
    end
  end
  return folder
end

--- A progress bar whose cancel button stops dtpilot.
local function cancellable(title, state)
  return dt.gui.create_job(title, false, function()
    state.cancelled = true
    local file = state.stop_file and io.open(state.stop_file, "w")
    if file then file:close() end
  end)
end

--- Why the run into OUT failed. A key that was refused is dropped, so that the panel asks for it again.
local function failure(out, ai)
  local why = read_all(out .. ".log"):match("[Ee]rror: ([^\n]+)") or "it failed"
  if ai and why:find("key was not accepted", 1, true) then
    os.remove(key_file(ai))
    if M.refresh then M.refresh() end
  end
  return why .. " (" .. out .. ".log)"
end

--- Shows several versions of one photo in a window: the usual edit, with the owner's styles, and
--- matched to their looks. With a FEELING: the usual edit and three strengths of that feeling by the
--- AI (an index of AIS). Each version ticked there goes on a new duplicate. Returns how many, and the
--- message shown.
function M.suggest(images, feeling, ai)
  local why
  if feeling then
    feeling = feeling:match("^%s*(.-)%s*$")
    if feeling == "" then why = "type a feeling first, such as: moody and nostalgic" end
  end
  why = why or problem(images, { look = LOOK_NONE, review = false, feeling = feeling, ai = ai })
  -- Installed beside dtpilot itself.
  local window = setting("program"):gsub("[^/\\]*$", "") .. "dtpilot-window" .. (WINDOWS and ".exe" or "")
  if not why and #images > 1 then
    why = "select one photo to suggest versions for"
  elseif not why and not exists(window) then
    why = "the window of dtpilot is missing (" .. window .. "): run install.sh again"
  end
  if why then
    dt.print(why)
    return 0, why
  end
  M.running = true
  local state = { cancelled = false }
  local job = cancellable("dtpilot suggests versions", state)
  local made, message = 0, nil
  local ok, err = pcall(function()
    local image = images[1]
    local runs = setting("runs")
    local out = runs .. "/versions-" .. os.date("%Y%m%d-%H%M%S")
    local args = { "versions", image.filename, setting("program"), "suggest", image.path .. "/" .. image.filename,
      "--out", out, "--beside-darktable" }
    local function add(...)
      for _, value in ipairs({ ... }) do args[#args + 1] = value end
    end
    if exists(setting("taste")) then add("--taste", setting("taste")) end
    add("--styles", export_used_styles())
    if setting("styles") ~= "" then add("--styles", setting("styles")) end
    if feeling then
      -- One word, so that a feeling that starts with a dash is still text.
      add("--feeling=" .. feeling)
      add(table.unpack(ai_arguments(ai)))
    elseif #M.references(setting("looks")) > 0 then
      add("--looks", setting("looks"))
    end
    local done = launch(args, out, state, window)
    if state.cancelled then
      message = "dtpilot cancelled: no duplicate was made"
    elseif not done then
      message = "dtpilot stopped: " .. failure(out, feeling and ai)
    else
      for sidecar in read_all(out .. ".log"):gmatch("pick: ([^\n]+)") do
        dt.database.duplicate(image):apply_sidecar(sidecar)
        made = made + 1
      end
      message = made == 0 and "dtpilot: no version picked, nothing was changed"
        or "dtpilot: " .. made .. (made == 1 and " new duplicate" or " new duplicates")
    end
  end)
  job.valid = false
  M.running = false
  if not ok then message = "dtpilot stopped: " .. tostring(err) end
  dt.print(message)
  dt.print_log(message)
  return made, message
end

--- The folders to learn from: the setting, split at semicolons.
local function photo_folders()
  local folders = {}
  for folder in setting("photos"):gmatch("[^;]+") do
    local path = folder:match("^%s*(.-)%s*$"):gsub("^~", (HOME:gsub("%%", "%%%%")))
    if path ~= "" then folders[#folders + 1] = path end
  end
  return folders
end

--- Learns the style again from the owner's edits (UNDO: goes back to the earlier one). dtpilot keeps
--- the old style unless the new one is closer to them. Returns whether it ran, and the message shown.
function M.learn(undo)
  local folder = setting("taste"):match("^(.*)/taste%.json$")
  local folders = photo_folders()
  local why
  if not M.supported then
    why = "dtpilot does not support darktable " .. dt.configuration.version
  elseif M.running then
    why = "dtpilot is still running"
  elseif not exists(setting("program")) then
    why = "dtpilot was not found at " .. setting("program") .. " (preferences, Lua options)"
  elseif not folder then
    why = "the taste file in preferences, Lua options must be called taste.json"
  elseif #folders == 0 and not undo then
    why = "choose the folders with your photos first (preferences, Lua options)"
  end
  if why then
    dt.print(why)
    return false, why
  end
  M.running = true
  local state = { cancelled = false }
  local job = cancellable(undo and "dtpilot: earlier style" or "dtpilot learns from your edits", state)
  local done, message = false, nil
  local ok, err = pcall(function()
    local args = { "relearn", "--out", folder }
    if undo then
      args[#args + 1] = "--undo"
    else
      for _, from in ipairs(folders) do
        args[#args + 1] = "--from"
        args[#args + 1] = from
      end
      local more = { "--runs", setting("runs"), "--beside-darktable", "--styles", export_used_styles() }
      for _, word in ipairs(more) do args[#args + 1] = word end
      if setting("styles") ~= "" then
        args[#args + 1] = "--styles"
        args[#args + 1] = setting("styles")
      end
    end
    local out = setting("runs") .. "/learn-" .. os.date("%Y%m%d-%H%M%S")
    done = launch(args, out, state)
    local text = read_all(out .. ".log")
    if state.cancelled then
      done, message = false, "dtpilot cancelled: your style is as it was"
    elseif done then
      message = "dtpilot: " .. (text:match("result: ([^\n]+)") or "done")
      if text:find("not reachable now", 1, true) then
        message = message .. " (a photo folder was not reachable)"
      end
      if not undo then M.report = folder .. "/learned.html" end
    else
      message = "dtpilot stopped: " .. (text:match("[Ee]rror: ([^\n]+)") or "it failed") .. " (" .. out .. ".log)"
    end
  end)
  job.valid = false
  M.running = false
  if not ok then done, message = false, "dtpilot stopped: " .. tostring(err) end
  if M.refresh then M.refresh() end
  dt.print(message)
  dt.print_log(message)
  return done, message
end

--- Runs dtpilot on the photos and puts each result on a new duplicate. Blocks its own thread only.
-- Returns the number of duplicates made and the message shown.
function M.run(images, options)
  local why = problem(images, options)
  if why then
    dt.print(why)
    return 0, why
  end
  M.running = true
  local state = { cancelled = false }
  local job = cancellable("dtpilot autopilot", state)
  local made, skipped, failed = 0, {}, nil
  local ok, err = pcall(function()
    local runs = setting("runs")
    local stamp = os.date("%Y%m%d-%H%M%S")
    local used_styles = export_used_styles()
    for i, group in ipairs(by_folder(images)) do
      if state.cancelled then break end
      local out = runs .. "/" .. stamp .. "-" .. i
      local finished = launch(M.arguments(group.path, group.names, out, options, used_styles), out, state)
      if state.cancelled then break end
      if not finished then
        failed = failure(out, options.ai)
        break
      end
      M.report = out .. "/report.html"
      for _, image in ipairs(group.images) do
        local sidecar = out .. "/" .. image.filename .. ".xmp"
        if exists(sidecar) then
          local duplicate = dt.database.duplicate(image)
          duplicate:apply_sidecar(sidecar)
          made = made + 1
        else
          skipped[#skipped + 1] = image.filename
        end
      end
    end
  end)
  job.valid = false
  M.running = false
  local message
  if not ok then
    message = "dtpilot stopped: " .. tostring(err)
  elseif state.cancelled then
    message = "dtpilot cancelled"
  elseif failed then
    message = "dtpilot stopped: " .. failed
  else
    message = "dtpilot is done"
  end
  message = message .. ": " .. made .. (made == 1 and " new duplicate" or " new duplicates")
  if #skipped > 0 then
    message = message .. ", skipped " .. table.concat(skipped, ", ") .. " (see the report)"
  end
  dt.print(message)
  dt.print_log(message)
  return made, message
end

--- Opens a file in the program the system uses for it.
function M.open(path)
  local open = { macos = "open", windows = "explorer" }
  if WINDOWS then path = path:gsub("/", "\\") end
  return dt.control.execute(command_line(open[OS] or "xdg-open", path))
end

local function preferences()
  local function register(name, label, tooltip, default)
    dt.preferences.register(SCRIPT, name, "string", "dtpilot: " .. label, tooltip, default)
  end
  register("program", "program", "the dtpilot program", PROGRAM)
  register("taste", "taste file", "taste.json written by `dtpilot taste`",
    DATA .. "/taste.json")
  register("looks", "look references", "the folder with your look references",
    DATA .. "/looks")
  register("hermes_url", "Hermes address", "the API server of your Hermes Agent, on this computer or elsewhere",
    "http://localhost:8642")
  register("photos", "photos to learn from",
    "the folders with your edited RAWs, separated by ; (an archive that is offline is fine)", HOME .. "/Pictures")
  register("styles", "styles", "the folder with .dtstyle files (empty: darktable's own)", "")
  register("runs", "results", "where each run's sidecars, previews and report go",
    DATA .. "/runs")
end

--- Takes over what was chosen in the setup window since darktable last started, once: after that
--- darktable's preferences count again.
local function take_setup()
  local text = read_all(DATA .. "/setup-settings"):gsub("\r", "")
  if text:match("^[^\n]*") ~= "dtpilot settings 1" then return end
  local saved = text:match("\nsaved=([^\n]+)")
  if not saved or saved == setting("setup_applied") then return end
  for _, name in ipairs({ "photos", "looks", "ai", "hermes_url" }) do
    local value = text:match("\n" .. name .. "=([^\n]+)")
    if value then dt.preferences.write(SCRIPT, name, "string", value) end
  end
  dt.preferences.write(SCRIPT, "setup_applied", "string", saved)
end

local function panel()
  if not M.supported then
    return dt.new_widget("label") {
      label = "dtpilot does not support darktable " .. dt.configuration.version
        .. ".\nIt works with " .. SUPPORTED .. " only and changes nothing.",
      halign = "start",
    }
  end
  local references = {}
  local note = dt.new_widget("label") { label = "", halign = "start" }
  local look, review, ai, address, key
  local feeling_note = dt.new_widget("label") { label = "", halign = "start" }

  function M.options()
    return {
      look = look.selected,
      reference = references[look.selected - LOOK_AI],
      review = review.value,
      ai = ai.selected,
    }
  end
  local function refresh()
    -- darktable calls back while the widgets are still being made.
    if not (look and review and ai and address and key) then return end
    local options = M.options()
    note.label = M.describe(options)
    feeling_note.label = AIS[options.ai] and M.describe_feeling(options.ai) or ""
    local one = AIS[options.ai] or {}
    address.visible = options.ai == AI_HERMES
    key.visible = one.key ~= nil
    if one.key then
      key.placeholder = exists(key_file(options.ai)) and "key saved; type a new one to replace it"
        or "key (" .. one.from .. ")"
      key.tooltip = "saved in " .. key_file(options.ai) .. ", which only you can read"
    end
  end

  --- Reads the looks folder again; the picked look stays picked if it is still there.
  function M.refresh_looks()
    local picked, choice = references[look.selected - LOOK_AI], look.selected
    local folder = setting("looks"):gsub("/+$", "")
    references = M.references(folder)
    for i = #look, LOOK_AI + 1, -1 do look[i] = nil end
    if picked then choice = LOOK_NONE end
    for i, path in ipairs(references) do
      -- A look in a subfolder shows it: "Night/Neon".
      look[LOOK_AI + i] = path:sub(#folder + 2):gsub("%.%w+$", "") .. " (this computer, no AI)"
      if path == picked then choice = LOOK_AI + i end
    end
    look.selected = choice
    refresh()
    return #references
  end

  look = dt.new_widget("combobox") {
    label = "look",
    tooltip = "moves tone and color toward one of your look references",
    table.unpack(LOOKS),
  }
  look.selected = LOOK_NONE
  M.refresh_looks()
  look.changed_callback = refresh
  review = dt.new_widget("check_button") {
    label = "review in the report (uses the AI below)",
    tooltip = "the AI notes the worst problem of each result in the report; it changes nothing",
    value = false,
    clicked_callback = refresh,
  }
  ai = dt.new_widget("combobox") {
    label = "AI",
    tooltip = "off until you pick one; only used by the options that say so",
    AIS[1].label, AIS[2].label, AIS[3].label, AIS[4].label, AIS[5].label, AIS[6].label, AIS[7].label,
  }
  ai.selected = AI_NONE
  for i, one in ipairs(AIS) do
    if one.flag == setting("ai") then ai.selected = i end
  end
  ai.changed_callback = function()
    if AIS[ai.selected] then dt.preferences.write(SCRIPT, "ai", "string", AIS[ai.selected].flag) end
    -- Never one service's key for another.
    if key then key.text = "" end
    refresh()
  end
  address = dt.new_widget("entry") {
    text = setting("hermes_url"),
    placeholder = "http://localhost:8642",
    tooltip = "the address of your Hermes Agent's API server, on this computer or elsewhere",
  }
  key = dt.new_widget("entry") {
    text = "",
    is_password = true,
    tooltip = "the key for the AI above",
  }
  M.refresh = refresh
  -- What was typed, kept for the run and the next time.
  function M.keep_typed()
    if address.text ~= "" then dt.preferences.write(SCRIPT, "hermes_url", "string", address.text) end
    if key.text ~= "" then
      M.save_key(ai.selected, key.text)
      key.text = ""
    end
    refresh()
  end
  refresh()

  --- What was typed is kept first; if that fails, nothing runs.
  local function after_keeping(run)
    local kept, why = pcall(M.keep_typed)
    if kept then run() else dt.print(tostring(why)) end
  end
  local feeling = dt.new_widget("entry") {
    text = "",
    placeholder = "a feeling, such as: moody and nostalgic",
    tooltip = "in your own words and language; up to 200 characters",
  }

  return dt.new_widget("box") {
    orientation = "vertical",
    look, review, ai, address, key, note,
    dt.new_widget("button") {
      label = "autopilot on new duplicates",
      tooltip = "runs dtpilot on the selected photos; each result goes on a new duplicate",
      clicked_callback = function()
        after_keeping(function() dt.control.dispatch(M.run, dt.gui.action_images, M.options()) end)
      end,
    },
    dt.new_widget("button") {
      label = "suggest versions",
      tooltip = "opens a window with versions of the selected photo: your usual edit, with the styles you use,\n"
        .. "and matched to your look references (up to three, a few minutes each).\n"
        .. "Tick the ones you want: each goes on a new duplicate. Runs on this computer, without AI.",
      clicked_callback = function() dt.control.dispatch(M.suggest, dt.gui.action_images) end,
    },
    feeling, feeling_note,
    dt.new_widget("button") {
      label = "versions for this feeling",
      tooltip = "opens the same window with your usual edit and three versions of the selected photo that show the\n"
        .. "feeling above: subtle, medium and strong, each with the AI's reason. Uses the AI picked above.\n"
        .. "Tick the ones you want: each goes on a new duplicate.",
      clicked_callback = function()
        after_keeping(function()
          dt.control.dispatch(M.suggest, dt.gui.action_images, feeling.text, M.options().ai)
        end)
      end,
    },
    dt.new_widget("button") {
      label = "learn from my changes",
      tooltip = "learns your style again from all your edits, in the folders set in preferences, Lua options;\n"
        .. "leave the darkroom first, so that darktable has saved your last edit.\n"
        .. "Runs on this computer, without AI. The old style stays unless the new one is closer to your edits.",
      clicked_callback = function() dt.control.dispatch(M.learn, false) end,
    },
    dt.new_widget("button") {
      label = "go back to the earlier style",
      tooltip = "uses the style from before the last change; press again to undo that",
      clicked_callback = function() dt.control.dispatch(M.learn, true) end,
    },
    dt.new_widget("button") {
      label = "refresh the looks",
      tooltip = "after adding or removing pictures in your looks folder",
      clicked_callback = function()
        local n = M.refresh_looks()
        dt.print("dtpilot: " .. n .. (n == 1 and " look" or " looks") .. " in " .. setting("looks"))
      end,
    },
    dt.new_widget("button") {
      label = "open the last report",
      clicked_callback = function()
        if M.report then
          dt.control.dispatch(M.open, M.report)
        else
          dt.print("no dtpilot run yet since darktable started")
        end
      end,
    },
  }
end

if M.supported then
  preferences()
  take_setup()
end
dt.register_lib("dtpilot", "dtpilot", true, false, {
  [dt.gui.views.lighttable] = { "DT_UI_CONTAINER_PANEL_RIGHT_CENTER", 20 },
  [dt.gui.views.darkroom] = { "DT_UI_CONTAINER_PANEL_LEFT_CENTER", 20 },
}, panel(), nil, nil)

return M
