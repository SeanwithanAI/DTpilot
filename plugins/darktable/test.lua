-- Tests of dtpilot.lua against a stand-in for darktable's Lua API; run by crates/pe-cli/tests/plugin.rs:
--   lua test.lua PLUGIN_DIR SCENARIO SCRATCH PROGRAM
local dir, scenario, scratch, program = table.unpack(arg)

local shown, applied, duplicated, lib, job, during = {}, {}, {}, nil, nil, nil
local exported = {}
local prefs = {
  program = program, taste = scratch .. "/taste.json", looks = scratch .. "/looks",
  styles = scratch .. "/styles", hermes_url = "http://localhost:8642",
  photos = scratch .. "/in; ~/more photos ;", runs = scratch .. "/runs dir",
}
local dt = {
  configuration = { version = scenario == "unsupported" and "5.8.0" or "5.6.2", config_dir = scratch .. "/config",
    tmp_dir = scratch, running_os = scenario == "windows" and "windows" or "linux" },
  preferences = {
    register = function(_, name) assert(prefs[name], "unknown preference " .. name) end,
    read = function(_, name) return prefs[name] end,
    write = function(_, name, _, value) prefs[name] = value end,
  },
  print = function(text) shown[#shown + 1] = text end,
  print_log = function() end,
  control = {
    execute = function(command)
      if during and command:find("' 'job' '", 1, true) then
        -- Cancel while the program runs: start it in the background, then press cancel.
        os.execute(command .. " &")
        os.execute("sleep 0.5")
        job.cancel()
        os.execute("sleep 0.5")
        return 256
      end
      local ok, _, code = os.execute(command)
      return ok and 0 or code
    end,
    dispatch = function(f, ...) f(...) end,
  },
  database = {
    duplicate = function(image)
      duplicated[#duplicated + 1] = image.filename
      return { apply_sidecar = function(_, path) applied[#applied + 1] = path end }
    end,
  },
  styles = { { name = 'My "warm" one' }, { name = "never used" },
    export = function(style, folder) exported[#exported + 1] = style.name .. " to " .. folder end },
  new_widget = function() return function(fields) return fields end end,
  register_lib = function(...) lib = { ... } end,
  gui = {
    views = { lighttable = "lighttable", darkroom = "darkroom" },
    create_job = function(_, _, cancel) job = { valid = true, cancel = cancel }; return job end,
  },
}
package.loaded["darktable"] = dt
package.path = dir .. "/?.lua"
local plugin = require "dtpilot"

local function image(folder, name) return { path = scratch .. "/" .. folder, filename = name } end
local function has(text, part) assert(text:find(part, 1, true), "`" .. part .. "` not in: " .. text) end
local usual = { look = 1, review = false, ai = 1 }

if scenario == "unsupported" then
  has(lib[6].label, "does not support darktable 5.8.0")
  local made, message = plugin.run({ image("in", "a.ARW") }, usual)
  assert(made == 0)
  has(message, "Nothing was changed")
  assert(#duplicated == 0)

elseif scenario == "options" then
  -- The panel says what each option uses, and updates when an option changes.
  local look, review, ai, _, _, note = table.unpack(lib[6])
  assert(look[1]:find("no AI") and look[2]:find("no AI") and look[3]:find("uses the AI"))
  has(look[4], "a ref (this computer, no AI)")
  has(note.label, "No AI. Everything runs on this computer.")
  assert(ai.selected == 1)
  review.value = true
  review.clicked_callback()
  -- AI is off until one is picked, and nothing runs without it.
  has(note.label, "AI is off until then")
  has(select(2, plugin.run({ image("in", "a.ARW") }, plugin.options())), "AI is off: pick an AI")
  ai.selected = 2
  ai.changed_callback()
  has(note.label, "Nothing is sent to the internet")
  ai.selected = 3
  ai.changed_callback()
  has(note.label, "Sends Anthropic small previews without metadata of\nthe selected photos.")
  look.selected = 3
  look.changed_callback()
  has(note.label, "the selected photos and your look references")
  -- What is said is what is run.
  local function args(options)
    return table.concat(plugin.arguments("/p", { "a.ARW" }, "/o", options), " ")
  end
  assert(not args(usual):find("--ai", 1, true) and not args(usual):find("--look", 1, true))
  has(args(plugin.options()), "--review --ai claude-code")
  ai.selected = 4
  ai.changed_callback()
  has(note.label, "billed to your API account")
  has(args(plugin.options()), "--look-closest --review --ai claude")
  look.selected, review.value = 4, false
  has(args(plugin.options()), "--look " .. scratch .. "/looks/a ref.jpg")
  assert(not args(plugin.options()):find("--ai", 1, true))
  -- A new look in a subfolder shows after a refresh, and the picked one stays picked.
  os.execute("mkdir -p '" .. scratch .. "/looks/A Night' && touch '" .. scratch .. "/looks/A Night/neon.jpg'")
  assert(plugin.refresh_looks() == 2)
  has(look[4], "A Night/neon (this computer, no AI)")
  has(look[5], "a ref (this computer, no AI)")
  assert(plugin.options().reference == scratch .. "/looks/a ref.jpg" and look.selected == 5)
  os.remove(scratch .. "/looks/a ref.jpg")
  assert(plugin.refresh_looks() == 1 and #look == 4 and look.selected == 1)
  -- By light with a review would hand the look to the AI: refused.
  local made, why = plugin.run({ image("in", "a.ARW") }, { look = 2, review = true, ai = 2 })
  assert(made == 0)
  has(why, "the AI picks the look too")

elseif scenario == "run" then
  local taste = assert(io.open(prefs.taste, "w"))
  taste:write([[{"styles": [{"style": "My \"warm\" one"}]}]])
  taste:close()
  -- A RAW and its duplicate run once; a second folder is a second run.
  local made, message = plugin.run({
    image("in it's", "a.ARW"), image("in it's", "a.ARW"), image("in it's", "skip.DNG"), image("in", "b.ARW"),
  }, usual)
  assert(made == 2, message)
  assert(table.concat(duplicated, " ") == "a.ARW b.ARW")
  has(applied[1], "/runs dir/")
  has(message, "2 new duplicates, skipped skip.DNG")
  assert(job.valid == false and not plugin.running)
  assert(plugin.report:find("report.html", 1, true))
  -- The used styles come from darktable itself, then the folder in the settings.
  assert(#exported == 1)
  has(table.concat(plugin.arguments("/p", {}, "/o", usual, "/used"), " "), "--styles /used --styles " .. scratch .. "/styles")

elseif scenario == "suggest" then
  local file
  local made, message = plugin.suggest({ image("in it's", "a.ARW") })
  assert(made == 0)
  has(message, "run install.sh again")
  file = assert(io.open(prefs.taste, "w"))
  file:write([[{"styles": [{"style": "My \"warm\" one"}]}]])
  file:close()
  -- A stand-in for the window: prints what it was given, and two picks.
  file = assert(io.open(scratch .. "/dtpilot-window", "w"))
  file:write("#!/bin/sh\nIFS='|'; printf %s \"$*\" > '" .. scratch .. "/args'\n"
    .. "echo 'version: {}'; echo 'pick: /o/1.xmp'; echo 'pick: /o/3 x.xmp'\n")
  file:close()
  os.execute("chmod +x '" .. scratch .. "/dtpilot-window'")
  made, message = plugin.suggest({ image("in it's", "a.ARW") })
  assert(made == 2, message)
  assert(table.concat(applied, "|") == "/o/1.xmp|/o/3 x.xmp" and #duplicated == 2)
  has(message, "2 new duplicates")
  assert(not plugin.running and job.valid == false)
  file = assert(io.open(scratch .. "/args"))
  local args = file:read("a")
  file:close()
  has(args, "versions|a.ARW|" .. program .. "|suggest|" .. scratch .. "/in it's/a.ARW|--out|")
  has(args, "|--styles|" .. scratch .. "/runs dir/used-styles|--styles|" .. scratch .. "/styles|")
  assert(#exported == 1 and exported[1] == 'My "warm" one to ' .. scratch .. "/runs dir/used-styles")
  has(args, "|--looks|" .. scratch .. "/looks")
  assert(not args:find("--ai", 1, true))
  -- One photo at a time.
  made, message = plugin.suggest({ image("in", "a.ARW"), image("in", "b.ARW") })
  assert(made == 0)
  has(message, "select one photo")

elseif scenario == "feeling" then
  -- As typed in the panel: quotes, symbols and other languages reach the program as they are.
  local ai, feeling, feeling_note, button = lib[6][3], lib[6][9], lib[6][10], lib[6][11]
  assert(button.label == "versions for this feeling")
  has(feeling_note.label, "need an AI: pick one above")
  has(feeling_note.label, "nothing is sent")
  dt.gui.action_images = { image("in it's", "a.ARW") }
  local typed = [[  "moody" & it's $(touch x) `y` %PATH% \ <b>; --ai=claude, 懐かしい、тёплый 🌙 ]]
  feeling.text = typed
  button.clicked_callback()
  has(shown[#shown], "AI is off: pick an AI")
  for i, where in ipairs({ "on this computer", "Sends Anthropic", "billed", "Sends the address above",
    "Sends OpenAI", "Sends Google" }) do
    ai.selected = i + 1
    ai.changed_callback()
    has(feeling_note.label, where)
    has(feeling_note.label, "the feeling you type")
  end
  button.clicked_callback()
  has(shown[#shown], "type your Gemini key")
  local file = assert(io.open(scratch .. "/dtpilot-window", "w"))
  file:write("#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '" .. scratch .. "/args'\n"
    .. "echo 'pick: /o/3.xmp'\n")
  file:close()
  os.execute("chmod +x '" .. scratch .. "/dtpilot-window'")
  local function args()
    local read = assert(io.open(scratch .. "/args"))
    local text = read:read("a")
    read:close()
    return text
  end
  ai.selected = 2
  ai.changed_callback()
  button.clicked_callback()
  has(shown[#shown], "1 new duplicate")
  assert(applied[1] == "/o/3.xmp" and #duplicated == 1)
  has(args(), "\n--feeling=" .. typed:match("^%s*(.-)%s*$") .. "\n--ai\nollama\n")
  assert(not args():find("--looks", 1, true) and not args():find("key-file", 1, true))
  -- Hermes: its address, and its key only as a file.
  ai.selected = 5
  ai.changed_callback()
  lib[6][5].text = "s3cret"
  button.clicked_callback()
  has(args(), "--ai\nhermes\n--ai-url\nhttp://localhost:8642\n--ai-key-file\n")
  assert(not args():find("s3cret", 1, true))
  -- Nothing typed, a line break, or more than one photo: nothing runs.
  local before = #duplicated
  has(select(2, plugin.suggest({ image("in", "a.ARW") }, "  ", 2)), "type a feeling first")
  has(select(2, plugin.suggest({ image("in", "a.ARW") }, "a\nout=/x", 2)), "line break")
  has(select(2, plugin.suggest({ image("in", "a.ARW"), image("in", "b.ARW") }, "calm", 2)), "select one photo")
  -- A refused key is dropped and asked for again; a failed AI makes no duplicate.
  file = assert(io.open(scratch .. "/dtpilot-window", "w"))
  file:write("#!/bin/sh\necho 'error: Hermes: the key was not accepted by x'; exit 1\n")
  file:close()
  has(select(2, plugin.suggest({ image("in", "a.ARW") }, "calm", 5)), "the key was not accepted")
  has(lib[6][5].placeholder, "API_SERVER_KEY")
  assert(#duplicated == before and not plugin.running)

elseif scenario == "real" then
  local made, message = plugin.run({ image("in", "a.ARW") }, usual)
  assert(made == 1, message)
  local file = assert(io.open(applied[1]))
  has(file:read("a"), "dtpilot|autopilot")
  file:close()

elseif scenario == "learn" then
  local done, message = plugin.learn(false)
  assert(done, message)
  has(message, "dtpilot: closer now (a photo folder was not reachable)")
  assert(plugin.report == scratch .. "/learned.html" and not plugin.running and job.valid == false)
  local file = assert(io.open(scratch .. "/args"))
  local args = file:read("a")
  file:close()
  has(args, "relearn --out " .. scratch .. " --from " .. scratch .. "/in --from " .. scratch
    .. "/more photos --runs " .. scratch .. "/runs dir --beside-darktable --styles " .. scratch
    .. "/runs dir/used-styles --styles " .. scratch .. "/styles")
  assert(not args:find("--ai", 1, true))
  done, message = plugin.learn(true)
  assert(done, message)
  file = assert(io.open(scratch .. "/args"))
  has(file:read("a"), "relearn --out " .. scratch .. " --undo")
  file:close()
  prefs.photos = " ; "
  done, message = plugin.learn(false)
  assert(not done)
  has(message, "choose the folders")
  prefs.taste = scratch .. "/other.json"
  has(select(2, plugin.learn(true)), "must be called taste.json")

elseif scenario == "fail" then
  local learned, why = plugin.learn(false)
  assert(not learned)
  has(why, "dtpilot stopped: it broke")
  local made, message = plugin.run({ image("in", "a.ARW") }, usual)
  assert(made == 0 and #duplicated == 0)
  has(message, "dtpilot stopped: it broke")
  assert(not plugin.running)

elseif scenario == "hermes" then
  local look, review, ai, address, key = table.unpack(lib[6])
  assert(address.visible == false and key.visible == false and key.is_password)
  review.value, ai.selected = true, 5
  ai.changed_callback()
  assert(address.visible and key.visible)
  has(key.placeholder, "API_SERVER_KEY")
  -- No key yet: asked for, nothing runs.
  local _, message = plugin.run({ image("in", "a.ARW") }, plugin.options())
  has(message, "type your Hermes key")
  address.text, key.text = "https://hermes.example", "s3cret"
  plugin.keep_typed()
  assert(key.text == "" and prefs.hermes_url == "https://hermes.example")
  has(key.placeholder, "key saved")
  local words = table.concat(plugin.arguments("/p", { "a.ARW" }, "/o", plugin.options()), " ")
  has(words, "--ai hermes --ai-url https://hermes.example --ai-key-file")
  assert(not words:find("s3cret", 1, true))
  -- The stand-in refuses the key: the saved one is dropped and asked for again.
  local _, refused = plugin.run({ image("in", "a.ARW") }, plugin.options())
  has(refused, "the key was not accepted")
  has(key.placeholder, "API_SERVER_KEY")
  -- OpenAI and Gemini: a key each and no address; what was typed for one is not kept for another.
  key.text, ai.selected = "for hermes", 6
  ai.changed_callback()
  assert(key.text == "" and key.visible and not address.visible)
  has(select(2, plugin.run({ image("in", "a.ARW") }, plugin.options())), "type your OpenAI key")
  key.text = "for openai"
  plugin.keep_typed()
  has(key.placeholder, "key saved")
  words = table.concat(plugin.arguments("/p", { "a.ARW" }, "/o", plugin.options()), " ")
  has(words, "--ai openai --ai-key-file")
  has(words, "/openai-key")
  assert(not words:find("--ai-url", 1, true) and not words:find("for openai", 1, true))
  ai.selected = 7
  ai.changed_callback()
  has(key.placeholder, "aistudio.google.com")
  has(plugin.describe(plugin.options()), "With a free key, Google may use them")
  has(select(2, plugin.run({ image("in", "a.ARW") }, plugin.options())), "type your Gemini key")

elseif scenario == "setup" then
  -- What was chosen in the setup window is taken over at the start, once.
  assert(prefs.photos == "/nas;/more" and prefs.ai == "claude" and prefs.setup_applied == "1-2")
  assert(prefs.looks == scratch .. "/looks" and prefs.program == program)
  assert(plugin.options().ai == 4)
  local ai = lib[6][3]
  ai.selected = 3
  ai.changed_callback()
  prefs.photos = "/changed in darktable"
  package.loaded["dtpilot"] = nil
  local again = require "dtpilot"
  assert(prefs.photos == "/changed in darktable" and again.options().ai == 3)

elseif scenario == "cancel" then
  during = true
  local made, message = plugin.run({ image("in", "a.ARW") }, usual)
  assert(made == 0 and #duplicated == 0)
  has(message, "dtpilot cancelled")

elseif scenario == "windows" then
  -- cmd.exe drops the outermost quotes, and every path keeps its own.
  local commands = {}
  dt.control.execute = function(command) commands[#commands + 1] = command return 0 end
  plugin.open("C:/Users/A B/report.html")
  assert(commands[1] == [[""explorer" "C:\Users\A B\report.html""]], commands[1])
  local made, message = plugin.run({ { path = "C:/Users/A B", filename = "a.ARW" } }, usual)
  assert(made == 0, message)
  has(commands[2], '""' .. program .. '" "make-folder" "')
  has(commands[3], '""' .. program .. '" "job" "' .. scratch .. "/dtpilot-")
  assert(not pcall(plugin.open, "C:/100%/report.html"))

elseif scenario == "missing" then
  prefs.taste = scratch .. "/none.json"
  -- Without a taste file: a standard edit, and the panel says so.
  has(plugin.describe(usual), "no taste file yet")
  assert(not table.concat(plugin.arguments("/p", {}, "/o", usual), " "):find("--taste", 1, true))
  prefs.program = scratch .. "/none"
  local _, message = plugin.run({ image("in", "a.ARW") }, usual)
  has(message, "dtpilot was not found at")
  local _, empty = plugin.run({}, usual)
  has(empty, "select at least one")
else
  error("unknown scenario " .. scenario)
end
print("passed " .. scenario)
