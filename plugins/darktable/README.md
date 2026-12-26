# The dtpilot panel for darktable 5.6.2

Close darktable, then from the project folder:

```sh
./install.sh                    # install or update
./install.sh --photos FOLDER    # also learn your style from the photos you edited in FOLDER (read only)
./install.sh --uninstall        # remove it; your runs and learned style stay
```

It needs darktable 5.6.2 and Rust. The panel is on the right in the lighttable and on the left in the
darkroom; each result goes on a new duplicate. Put look references into `~/.local/share/dtpilot/looks`, or
choose another folder in preferences → Lua options, then press **refresh the looks**. Subfolders are read too.

The AI options are off until you pick one: gemma through Ollama on this computer, Claude with your plan
(needs Claude Code, signed in), Claude's paid API (`ant auth login` or `ANTHROPIC_API_KEY`), a Hermes Agent, OpenAI or
Google Gemini (the panel asks for the key).

**versions for this feeling** needs one of them: it sends the feeling you typed, the photo's measured brightness and
color, and small previews without metadata. The text under the box says to whom.

**learn from my changes** learns from the folders in preferences → Lua options → "photos to learn from" (default
`~/Pictures`; separate several with `;`).

If you use darktable's script manager, do not also start dtpilot there: it would load twice.
