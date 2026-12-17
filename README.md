# ddt.hx

A [Helix](https://helix-editor.com) plugin that adds a drop-down terminal.

![ddt.hx demo](.github/assets/demo.gif)

## Installation and Plugin Registration

ddt.hx requires [Helix's Steel fork](https://github.com/mattwparas/helix), by `mattwparas`.

### Installation

```sh
forge pkg install --git https://github.com/fabiocfabini/ddt.hx.git
```

### Registration

Add the following to your `init.scm`:

```scheme
(require "ddt/ddt.scm")

;; Optional: settings (these are the defaults; see Configuration below)
(ddt-configure! #:position 'bottom
                #:height 1
                #:shell #f
                #:keys (hash 'new "A-t" 'next "A-l" 'prev "A-h"
                             'grow "A-k" 'shrink "A-j" 'focus "A-\\"
                             'scroll-up "S-pageup" 'scroll-down "S-pagedown"))
```

The terminal runs your `$SHELL` in Helix's working directory, with Helix's environment, so your
prompt, aliases and rc files are the ones you have outside Helix. Its colours are passed through to
the terminal Helix runs in, so your palette and default colours apply.

## Usage

| Command | Function |
| --- | --- |
| `:ddt-grow` | Open the terminal, or make it a third taller, up to the full screen. |
| `:ddt-shrink` | Make the terminal a third shorter. From a third, hide it; the shell keeps running. |
| `:ddt-focus` | Move the focus between the terminal and the editor. The terminal stays up. |
| `:ddt-toggle` | Show or hide the terminal. |
| `:ddt-new` | Open another terminal in a new tab. |
| `:ddt-next` / `:ddt-prev` | Switch to the next or previous tab. |
| `:ddt-send` | Run the selection, or the current line, in the terminal. The editor keeps the focus. |
| `:ddt-close` | End the current terminal. `exit` in the shell does the same. |

The terminal opens a third of the screen tall and only grows and shrinks in thirds. Clicking the
editor or the terminal gives it the focus. The editor makes room for the terminal, so none of
it is hidden; at full screen the terminal covers it. The mouse wheel scrolls through the terminal's history, or reaches the program
when it uses the mouse. Typing goes back to the live screen. **Text a program copies (OSC 52) goes
to the system clipboard.**

## Keybindings

`Alt+k`, `Alt+j` and `Alt+\` work from the editor and from the terminal. The other keys work
while the terminal has focus:

| Keys | Command |
| --- | --- |
| `Alt+k` | `:ddt-grow` |
| `Alt+j` | `:ddt-shrink` |
| `Alt+\` | `:ddt-focus` |
| `Alt+t` | `:ddt-new` |
| `Alt+l` | `:ddt-next` |
| `Alt+h` | `:ddt-prev` |
| `Shift+PageUp` / `Shift+PageDown` | Scroll the history by half a screen |

Change them with `#:key` and `#:keys` (see Configuration). To bind the other commands in the
editor yourself:

```scheme
(require "helix/keymaps.scm")
(keymap (global) (normal (space (t ":ddt-send"))))
```

## Configuration

`ddt-configure!` takes these optional keyword arguments:

| Option | Default | Values |
| --- | --- | --- |
| `#:key` | `#f` | A key that shows and hides the terminal, in Helix's notation (`C-`, `A-`, `S-`), e.g. `"C-\\"`. |
| `#:position` | `'bottom` | `'bottom` or `'top` of the screen. |
| `#:height` | `1` | The height the terminal opens at, in thirds of the screen (`1` to `3`). |
| `#:shell` | `#f` | The command to run, e.g. `'("zsh" "-l")`. `#f` runs `$SHELL`. |
| `#:keys` | see above | The keys, by action: `'new`, `'next`, `'prev`, `'grow`, `'shrink`, `'focus`, `'scroll-up`, `'scroll-down`. Only the ones you change are needed. |

## Plugin API

Other plugins can run their own programs in ddt. [dev.hx](https://github.com/fabiocfabini/dev.hx)
uses this to run a dev container's editor and shell.

* `(ddt-register-profile! name #:argv thunk #:active? thunk #:label str)` adds a kind of
  terminal. While `(active?)` is true, `Alt+k` opens this profile's terminal instead of a shell on
  the host.
* `(ddt-toggle-profile! name)` shows or hides that profile's terminal.
* `(ddt-open-fullscreen! argv on-exit #:on-request f)` runs a program over the whole editor.
  `Alt+k`, `Alt+j` and `Alt+\` still reach ddt. A program inside asks for something with `(ddt-request-host! name)`,
  and `f` gets `name`.
* `(ddt-set-delegate! thunk)` makes opening the terminal call `thunk` instead.

**Limitations:**
* The terminal is an xterm-256color emulator: strikethrough, curly underlines and images aren't
  drawn.
* Helix's key menus (`Space`, `g`, ...) only get the editor's part of the screen, and Helix doesn't
  tell plugins when one is open. A terminal at the top or bottom, or at full screen, steps aside
  while a menu of one of Helix's default keys is open (`Space`, `g`, `z`, `Z`, `m`, `[`, `]`,
  `Ctrl+w`). A menu under a key you added yourself may be cut short.
* Text can't be selected with the mouse in a program that uses the mouse itself (tmux, vim with
  `mouse=a`): the drags go to the program.
* `Shift+Enter`, `Ctrl+Enter` and the like only reach the terminal's programs if the terminal Helix
  runs in sends them as keys of their own (kitty, WezTerm, Ghostty, foot, or tmux with
  `extended-keys`).
* Tested on Linux x86_64.

## Dependencies

- [Helix Steel fork](https://github.com/mattwparas/helix)
- [Steel](https://github.com/mattwparas/steel)

## AI Disclosure

This plugin was developed with the help of Claude Opus 5.5. An integrated terminal is what I
missed most in Helix. dev.hx already had one for its dev containers, so Claude moved it into its
own plugin and did essentially all of the coding, with only a few design decisions on my part. I'm
making it available in case anyone else is looking for a drop-down terminal in Helix.

## License

[MIT](LICENSE)
