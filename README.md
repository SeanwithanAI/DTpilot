# dtpilot: an autopilot for darktable

dtpilot does your easy edits in [darktable](https://www.darktable.org) for you. It learns how you usually
edit, makes that edit on a new duplicate of each photo you select, and can also move a photo toward a look you
like. You fine-tune the result in darktable as usual.

- **Your photos are never changed.** RAW files are only read, and each result goes on a new duplicate.
- **It runs on your computer.** AI is optional and off until you pick it.
- **darktable 5.6.2 only.** With any other version it says so and does nothing.
- **No account needed**, and nothing to pay for unless you choose a paid AI.

[Install](#install) · [The best workflow](#the-best-workflow) · [Versions](#versions-to-choose-from) ·
[Learning](#learning-your-style) · [Looks](#looks) · [AI](#ai-if-you-want-it) · [Problems](#if-something-goes-wrong)

![The dtpilot panel in darktable](docs/images/panel-usual.png)

## Install

First install **darktable 5.6.2**, start it once and close it.

| System | How far it is |
|---|---|
| Linux | in daily use |
| Windows, macOS | **for testing.** It builds and passes its automatic tests there, but nobody has used it with darktable yet. Try it on copies of a few photos first. |

### Linux

You need [Rust](https://rustup.rs). From the project folder:

```sh
./install.sh                    # install, or update after a new version
./install.sh --photos FOLDER    # also learn your style from the photos you edited in FOLDER
./install.sh --uninstall        # remove it; your looks, runs and learned style stay
```

FOLDER holds your RAWs with darktable's `.xmp` files next to them; dtpilot only reads it.

### Windows and macOS

1. Download the file for your system from [Releases](https://github.com/SeanwithanAI/DTpilot/releases):
   `dtpilot-windows-x64.zip`, or `dtpilot-macos-arm64.zip` for a Mac with an Apple chip (M1 or newer; there is none for
   Intel Macs). Unpack it. Keep `dtpilot` and `dtpilot-window` in the same folder.
2. Open **dtpilot-window** (Windows) or **dtpilot** (macOS). The program is not signed, so your system warns you the first
   time:
   - **Windows:** choose **More info**, then **Run anyway**.
   - **macOS:** close the warning, then choose **Open Anyway** in System Settings → Privacy & Security.
3. Read what it would change, and press **install**.

![The setup window: it lists every file first](docs/images/setup.png)

To update, do the same with the new file. To remove dtpilot, press **remove dtpilot** in the same window.

### After installing

Start darktable. The panel is on the right in the lighttable and on the left in the darkroom. Until dtpilot knows your style
you get a standard edit, and the panel says so. To teach it, press
**learn from my changes**.

The folders to learn from, your looks folder and the AI can be set in the setup window (start `dtpilot-window` again to
change them; darktable takes them over when it next starts), or in darktable's preferences → Lua options.

## The best workflow

1. **Import** your RAWs into darktable.
2. **Select** the photos and press **autopilot on new duplicates**. The usual edit takes under a minute a photo.
   It includes darktable's auto color harmony at a gentle strength (0.2); change it in **color harmonizer**.
3. **Fine-tune** the new duplicates. **Open the last report** shows before and after, and what was changed and why.
4. **Export** your finished photos.
5. **Leave the darkroom**, so that darktable saves your last edit, and press **learn from my changes** now and then. It takes
   a minute or two.
6. **Tidy up**, if you like a small library:
   1. In darktable choose **remove from library**, *not* "delete from disk".
   2. Then move the RAW **and every `.xmp` that starts with its name** to your archive or NAS. A duplicate has its
      own file, such as `Photo_01.ARW.xmp`.

## Versions to choose from

Select one photo and press **suggest versions**. A window opens and fills up:

- your usual edit, within seconds;
- your usual edit with each darktable style you have used before;
- your usual edit matched to up to three of your look pictures, a few minutes each.

Click a picture to see it large, tick the ones you want and press **make duplicates**. You can do that before all are
ready. This runs on your computer, without AI.

### Versions for a feeling

Type a feeling into the box in the panel, such as `moody and nostalgic`, in your own words and language, and press
**versions for this feeling**. The same window shows your usual edit and three versions of it: **subtle**, **medium** and
**strong**, each with a sentence that says what it does. Tick the ones you want, as above. It takes one to two minutes.

![A feeling typed in the panel](docs/images/panel-feeling.png)

This needs an AI, so pick one in the panel first ([the choices](#ai-if-you-want-it)). The AI chooses brightness, contrast,
blacks, color strength, warmth and tints within fixed limits, sees the result from darktable, and may correct it twice.
Then dtpilot checks each version itself. Photos that are already dark are never made darker, and at night
lamps and signs keep their own colors. One that is too dark, too bright or looks like its neighbor is left out, and so
is one whose settings the AI got wrong; the window says why.

It changes the whole picture: there are no masks for faces or skies. On the command line:

```sh
dtpilot suggest PHOTO.ARW --out FOLDER --feeling="moody and nostalgic" --ai ollama
```

## Learning your style

**learn from my changes** reads your edits again and updates how dtpilot edits:

- photos you edited yourself in darktable, with or without dtpilot, duplicates included;
- the settings you changed on dtpilot's results. Results you left alone teach nothing, and neither do results
  made with a look or for a feeling.

The new style is used only if it comes closer to your real edits; otherwise the old one stays. **go back to the
earlier style** undoes the last change, and **open the last report** shows what was learned.

Set the folders in darktable's preferences → Lua options → "photos to learn from", separated by `;`, for example
`~/Pictures;/mnt/nas/Photography`. An archive that is offline is fine: what was learned from it stays.

### Good to know

- **Your edits live in the `.xmp` files.** A RAW without its `.xmp` has lost its edit. In darktable's preferences, keep
  "write sidecar file for each image" on.
- dtpilot learns from those files, not from darktable's library, so removing a photo from the library does not
  matter, and you never need to import old photos just for learning.
- **Photos you never edited, or only cropped, are ignored** when it learns.
- Edits from other programs are not read. Their finished JPGs still work as look references.

## Looks

A look is a finished JPG or PNG whose tone and color you want.

1. Put it into dtpilot's `looks` folder, or choose your own folder in darktable's preferences → Lua options. dtpilot's
   folder is `~/.local/share/dtpilot` on Linux and macOS, and `%LOCALAPPDATA%\dtpilot` on Windows.
2. Press **refresh the looks**. Subfolders work too: a picture in `Night` shows as `Night/Neon`.
3. Pick it under **look**. It takes about 1.5 to 3 minutes a photo, or 6 if the photo is far from the look.

![A look picked in the panel, with the AI review on](docs/images/panel-look.png)

A look works best when the reference resembles your photo: night for night, street for street. It matches tone
and color, dims blown lights and opens dark shadows. It does not draw masks around objects or retouch. Matching a
look uses no AI.

**By light** and **by scene** pick one of your looks for each photo.

## AI, if you want it

AI is off until you pick one. It is used only by **by scene**, **review in the report** and **versions for this
feeling**. The review names the worst problem of each result and changes nothing. The panel always says what is sent and
where. Photos go out only as small previews without metadata; for a feeling, the text you typed and the measured
brightness and color go with them.

| Choice | Where it runs | What you need |
|---|---|---|
| gemma | this computer | [Ollama](https://ollama.com) with `gemma4:12b` |
| Claude, your plan | internet | Claude Code, signed in |
| Claude, paid API | internet, billed | `ant auth login`, or `ANTHROPIC_API_KEY` |
| Hermes Agent | your server | its address and key |
| OpenAI | internet, billed | an API key from [platform.openai.com](https://platform.openai.com) |
| Google Gemini | internet; free and paid keys | an API key from [aistudio.google.com](https://aistudio.google.com) |

![Hermes Agent in the panel](docs/images/panel-hermes.png)

Each key is saved in a file only you can read; type it in the setup window or in the panel. A Hermes server on the internet
needs an `https` address. **With a free Gemini key, Google may use what is sent to improve its products, and people
there may see it;** with a paid one it does not.

OpenAI and Gemini are new and have not been tried with a real account yet.

## If something goes wrong

- **No panel:** check that darktable is 5.6.2, close it and install dtpilot again.
- **"dtpilot stopped":** the message names a log file with the details. A stopped run makes no duplicate for the
  photos it was working on.
- **iPhone ProRAW (`.DNG`)** is skipped: darktable 5.6.2 cannot open it.
- **"needs the program exiv2"**: a few RAW types, such as Fujifilm's `.RAF`, need [exiv2](https://exiv2.org) installed as well.
- **You do not like a result:** choose "remove from library" for the duplicate. The original's edit is untouched.

## More

[The panel in detail](plugins/darktable/README.md). Every command: `dtpilot --help`.

License: GPL-3.0-or-later.
