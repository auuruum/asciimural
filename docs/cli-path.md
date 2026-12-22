# The terminal command

Settings → System → "Terminal command", or `asciimural path add`, lets any
terminal run `asciimural` from any folder. It is off until you turn it on.
Nothing needs administrator rights, and portable copies never change it.
Decision: [ADR 0035](adr/0035-terminal-command.md).

```sh
asciimural path          # what is set up, or what turning it on would change
asciimural path add      # set it up for your user account
asciimural path remove   # undo what `add` did
```

While it's off, the Settings hint and `asciimural path` say exactly what
turning it on will change. asciimural records each change as it makes it.
Turning it off undoes only recorded changes that are still exactly as it
made them:

- Anything that was there before is never claimed, even a link or PATH
  entry that already runs this copy.
- Entries or lines you edited or duplicated are left alone, and the switch
  is disabled until you fix them: keep one unchanged copy or remove them
  all.
- Entries you removed by hand are no longer asciimural's.

## Windows

[Setup](testing/windows-installer.md) offers the same change as a preselected
task. Clear it to leave your PATH alone. Uninstall checks the ownership
record again and never cleans up another copy's stale entry.

This copy's folder goes at the end of your user PATH
(`HKCU\Environment\Path`), so it never hides another program. The value
keeps its type, `%VARIABLES%`, empty entries and order. The record is
`HKCU\Software\asciimural\CliPath`. Open a new terminal to use it; Windows
Terminal may need to be restarted. Folders whose names contain `;`, `%` or
`"` are refused, as is a PATH that would pass 32,767 characters.

To undo by hand: remove the folder from your user `Path` in Settings →
System → About → Advanced system settings → Environment Variables, then
delete `HKCU\Software\asciimural\CliPath`.

## Linux and macOS

If one of your own bin folders (`$XDG_BIN_HOME`, `~/.local/bin` or `~/bin`)
is on PATH, asciimural adds a link named `asciimural` there. Otherwise it
makes `~/.local/bin` (or `$XDG_BIN_HOME`) and adds these marked lines for
your login shell:

| shell | file |
|---|---|
| bash | `~/.bashrc` (Linux), `~/.bash_profile` (macOS) |
| zsh | `$ZDOTDIR/.zshenv`, or `~/.zshenv` |
| fish | `~/.config/fish/conf.d/asciimural.fish`, its own file |

```sh
# Added by asciimural so terminals find it. `asciimural path remove` takes it out.
case ":${PATH}:" in *:'/home/you/.local/bin':*) ;; *) export PATH="${PATH:+${PATH}:}"'/home/you/.local/bin' ;; esac
```

The folder goes last on PATH. asciimural refuses, and says why, when it
can't do this safely: another shell, a startup file that is a link or has
other names, lines it has no record of, or a folder other users can write
to. On macOS, making `~/.bash_profile` would hide `~/.profile`, so that is
refused too. The record is `cli-path.json` in the data folder
(`~/.local/share/asciimural` on Linux, `~/Library/Application
Support/asciimural` on macOS).

Bash login shells on Linux read `~/.bashrc` only when `~/.bash_profile` or
`~/.profile` sources it, as most distributions do.

To undo by hand: delete the link and the marked lines, then `cli-path.json`.

## What Settings shows

The switch is on when asciimural set it up for this profile. The hint says
whether terminals can use it now, whether a new terminal is needed, and
whether another `asciimural` comes first on PATH. Settings reads the state
when it opens and once a second while it is visible. The app may not see
your shell's PATH (macOS apps never do), so it can ask for a new terminal
when one already works.
