# Insaniquarium Deluxe Revibed — A Rust/Bevy enhancement port

A Claude Opus 5.5 powered port of Popcap's Insaniquarium Deluxe to Rust on the Bevy
engine. This was made as a personal project for self-education purposes. **As this was built primarily by AI, please run all code at your own risk**. 

This repository contains no game data. You are required to provide your own copy of Insaniquarium Deluxe. Please support the official release!
(the Steam version works). (Seriously, it's $5, or $1 on sale)

https://store.steampowered.com/app/3320/Insaniquarium_Deluxe/

**Mac users:** See [Step by step (from a fresh Mac install)](#step-by-step-from-a-fresh-mac-install).

## Software Requirements

- Windows 10/11 x64
- Your own copy of Insaniquarium Deluxe
- Rust stable (1.85+, MSVC toolchain) via [rustup]([https://rustup.rs](https://rust-lang.org/tools/install/)), plus Visual Studio
  C++ Build Tools
- A GPU with Vulkan, DirectX 12 or OpenGL support
- Python 3 (Optional, if you want to use the "HD art"). 

## Hardware Requirements

**Running with Original art**
- Any graphics card with DirectX 12 or Vulkan support
- 4 GB RAM

**Running with HD art** 
- 8 GB RAM (the game uses about 2.2 GB)
- A 4-core CPU or better
- About 475 MB of free disk space (430 MB HD art, plus the 45 MB upscaler)
- A Vulkan-capable graphics card, to run the upscaler once

## New Features/QOL improvements:
- Middle click toggles "hold to collect": While it's on, holding the left mouse button collects any money under the cursor. A notice shows ON or OFF. The middle button no longer acts as a click in the game. (my index finger hurts sometimes from the clicking. Off by default)

- Custom Cursors works: with it ticked in Options, the game's own pointer, hand and dragging cursors are drawn (scaled with the window), as in the original. With it off, the matching Windows cursor shows (arrow, hand, text).

- Hardware Acceleration is always on: the game always uses the original's 3D look (shadows, light rays, tank decorations, smooth stretching), so the option is gone from Options.

- Kid Mode: a per-profile checkbox in Options (changeable from the main menu only) that makes the game gentler for younger players. Once a fish turns yellow it starves three times slower, up to 5 pets come along into each tank (instead of 3), fish swim away from nearby aliens so there's time to fight back, and money falls at 66% speed and stays on the floor twice as long. Off by default, saved with the profile.

- Debug menu (experimental): press F1. It shows the frame rate, game updates per second, window size, HD art status, scaling filter, game speed, money and shells. 

- Scales with the window: The game fills the window at any size and keeps its original 4:3 aspect ratio (black bars on the sides).

- Optional HD art (off by default):
Upscales every image and font 4× from your own copy of the game, powered by Real-ESRGAN. The game then draws at 4× resolution with that art, at 60 fps. HD art loads in the background as screens load, so there's no extra startup time. Delete the hd folder, or set WINFISH_NO_HD=1, to go back to the original art.



## Step by step (from a fresh Windows install)

This gets the game running with its original art.

1. **Install the game** (for example from Steam) and note its folder, e.g.
   `C:\Program Files (x86)\Steam\steamapps\common\Insaniquarium Deluxe`. I would recommend making a separate copy of the game in a new folder where it will reside next to the revibed version.
2. **Install the Visual Studio C++ Build Tools** (Rust dependency on Windows): Download them
   from https://visualstudio.microsoft.com/visual-cpp-build-tools/, run the installer, tick
   **"Desktop development with C++"** and install.
3. **Install Rust**: Download 'rustup-init.exe' from https://rust-lang.org/tools/install/, run it and accept the default options.
4. **Get this repository**: Pull down the latest release and unzip it. Place the unzipped folder in your desired location, preferably sitting next to the original game.
5. **Build the game**: open a new Command Prompt, navigate to the unzipped folder and run:
   ```
   cargo run --release -- "C:\path\to\Insaniquarium Deluxe"
   ```
   Without a specified path, the port looks for ..\Insaniquarium Deluxe next to this folder.
   The first build takes a few minutes, the game will launch upon completion. The game is built as `target\release\winfish_rs.exe`.
   The libopenmpt DLLs (music) are copied next to it and must stay beside it.
7. **Play**: Start the game using winfish_rs.exe:
   This can be found under Insaniquarium-Deluxe-Revibed\target\release.
   You can additionally make a desktop shortcut to `winfish_rs.exe` and
   add the game path (in quotes) to the end of its **Target**. If this folder sits next to
   the game folder and the game folder is named `Insaniquarium Deluxe`, no path is needed.

## Additional steps if using the HD Art

Do the steps above first. Then:

1. **Install Python 3** from https://www.python.org/downloads/. In the installer, tick
   **"Add python.exe to PATH"**.
2. **Install Pillow** (the image library the upscale tool uses). Open a new Command Prompt
   and run:
   ```
   pip install pillow
   ```
3. **Download Real-ESRGAN**: from https://github.com/xinntao/Real-ESRGAN/releases/tag/v0.2.5.0
   download `realesrgan-ncnn-vulkan-20220424-windows.zip` (about 45 MB) and unzip it to a
   folder of your choice, e.g. `C:\Tools\realesrgan`. That folder should contain
   `realesrgan-ncnn-vulkan.exe` and a `models` folder.
4. **Make the HD art.** Go to the root of your Insaniquarium-Deluxe-Revibed port folder and run *upscale_art.bat* file:
   
   Answer the prompts, first entering the path to the root of your Insaniquarium Deluxe folder (if it's located next to the Insaniquarium-Deluxe-Revibed port folder, you can just hit enter) then the root of Real-ESRGAN.
   It takes a few minutes, will display the following line of text at first "skipped images/editbox: not found", then eventually will print one line per image. When it ends with `wrote ...\hd`. Upon completion, the Insaniquarium Deluxe game folder will have a new `hd` folder (about 430 MB). If the game is under
   `Program Files`, run the Command Prompt as administrator so the tool can write there.
6. **Turn the HD art on**: Start the game with `Play HD.bat` in the Insaniquarium-Deluxe-Revibed port folder (first edit its `GAME=` line if your game
   isn't in an `Insaniquarium Deluxe` folder next to this one). For a desktop shortcut, add
   the game path and `--hd` to the end of its **Target**. It can also be toggled via the debug menu.

Without `--hd` the game always uses the original art, whether or not the `hd` folder exists.
To remove the HD art, delete the `hd` folder.

## Step by step (from a fresh Mac install)

This gets the game running with its original art. Tested on Apple Silicon; Intel
Macs have not been tested yet. Allow several GB for the tools and first build.

1. **Buy the game** from [Steam](https://store.steampowered.com/app/3320/Insaniquarium_Deluxe/)
   and sign in to [Steam for Mac](https://store.steampowered.com/about/). You need
   the full game, not the demo. Steam lists it as Windows-only, but the port runs
   natively on your Mac using the original game data.
2. **Download the Windows files**: Open Terminal (Command–Space, type Terminal)
   and run:
   ```sh
   open "steam://open/console"
   ```
   In **Steam's Console tab**, enter:
   ```text
   @sSteamCmdForcePlatformType windows
   ```
   Install Insaniquarium Deluxe from your Library. If Install is still unavailable,
   run `open "steam://install/3320"` in **Terminal**. Pause other downloads until
   this one finishes, then restore the Mac platform in **Steam's console**:
   ```text
   @sSteamCmdForcePlatformType macos
   ```
3. **Copy the game data**: In Terminal, run:
   ```sh
   mkdir -p "$HOME/Games/insaniquarium"
   open "$HOME/Games/insaniquarium"
   ```
   In Steam, right-click the game and choose **Manage → Browse local files**.
   Copy the entire **Insaniquarium Deluxe** folder into the folder you just opened.
   It should contain `images`, `sounds`, `music`, `properties`, etc.
4. **Install the build tools** (skip anything already installed):
   Run `xcode-select --install` in Terminal and finish the installation dialog.
   Install [Homebrew](https://brew.sh/), including its **Next steps** to add it to
   your shell. Then install the music library:
   ```sh
   brew install libopenmpt
   ```
   Install the latest stable [Rust](https://rust-lang.org/tools/install/) using
   the macOS command on that page and accept the defaults. Then run:
   ```sh
   . "$HOME/.cargo/env"
   ```
   If you already use rustup, update with `rustup update stable`. On Apple Silicon,
   use native tools rather than running Terminal under Rosetta.
5. **Get this repository and build the game**: In Terminal, run:
   ```sh
   cd "$HOME/Games/insaniquarium"
   git clone https://github.com/ITSTDMCC/Insaniquarium-Deluxe-Revibed.git
   cd Insaniquarium-Deluxe-Revibed
   export LIBRARY_PATH="$(brew --prefix libopenmpt)/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
   cargo build --release --locked
   ```
   The `LIBRARY_PATH` line tells the build where to find the music library; repeat
   it if building in a new Terminal session. The first build takes several minutes.
   Wait for **Finished**. The game is built as `target/release/winfish_rs`.
6. **Play**: Run this in Terminal whenever you want to play:
   ```sh
   cd "$HOME/Games/insaniquarium/Insaniquarium-Deluxe-Revibed"
   ./target/release/winfish_rs "../Insaniquarium Deluxe"
   ```
   No rebuild needed. Keep libopenmpt installed, and launch this executable instead
   of Steam's Play button. Saves are in `Insaniquarium Deluxe/userdata` in your
   copied game folder; keep that folder when updating.

The `.bat` files for HD art are Windows scripts. Mac HD generation has not been
checked; get the original art working first.

## Building with an AI agent

An AI coding agent (for example Claude Code) can do the setup for you. It will ask before it
installs anything. Replace the path with your own game folder and give it one of these
prompts.

**Without HD art:**

> Clone https://github.com/ITSTDMCC/Insaniquarium-Deluxe-Revibed and read the README. The
> game files are at `C:\path\to\Insaniquarium Deluxe`. Follow "Step by step (from a fresh
> Windows install)" to build the game.

**With HD art:**

> Clone https://github.com/ITSTDMCC/Insaniquarium-Deluxe-Revibed and read the README. The
> game files are at `C:\path\to\Insaniquarium Deluxe`. Follow "Step by step (from a fresh
> Windows install)" and then "Additional steps if using the HD Art" to build the game and
> make the HD art.

When the agent is done, start the game yourself:
```
target\release\winfish_rs.exe "C:\path\to\Insaniquarium Deluxe"
```
Add `--hd` at the end (or double-click `Play HD.bat`) to play with the HD art.

## HD art (optional, Powered by https://github.com/xinntao/real-esrgan)

The game uses its original art unless you start it with `--hd`. HD art is made once, on your
PC, from your own copy of the game. Every image and font is enlarged 4x by Real-ESRGAN (an
AI upscaler) and saved in a new `hd` folder inside the game folder. Your original game files
are never changed, and no game art is stored in this repository.

Needs: about 475 MB of free disk space, a graphics card with Vulkan support (for the
upscaler), and 8 GB of RAM to play with HD art (the game then uses about 2.2 GB).

## Layout

- `src/game/` — the game's classes (board, fish, aliens, pets, screens, dialogs, ...)
- `src/sexy/` — the parts of the PopCap framework the game relies on
- `src/host/` — the Bevy side: window, input, rendering, sound, music (libopenmpt), saves,
  and the test hooks above
- `port/` — `NOTES.md` (conventions and replaced pieces), `manifest.csv` (coverage),
  `stl_instances.csv`, screenshots
- `tools/` — scripts that generate the vtables and manifest from the reference database
- `vendor/libopenmpt/` — libopenmpt 0.8.9 (BSD-3-Clause), the MO3 music player

## Playing without a screen (scripted runs)

An AI agent or a test can play the game through environment variables:

| Variable | Effect |
|---|---|
| `WINFISH_SCRIPT=@steps.txt` | Input at given frames (or the script inline instead of `@file`). |
| `WINFISH_SNAPSHOT="900:a.png\|1500:b.png"` | Saves the 640×480 screen at those frames; quits after the last one. |
| `WINFISH_FIXED_STEPS=1` | One logic update per rendered frame, so runs are reproducible. |
| `WINFISH_AUTOPLAY=1` | The port plays by itself (shoots aliens, collects coins, feeds, buys). |
| `WINFISH_NO_SAVE=1` | Saves stay in memory (nothing written to the game folder). |
| `WINFISH_NO_AUDIO=1` | No sound or music. |
| `WINFISH_HD=1` | Same as `--hd`: uses the HD art (see below). |
| `WINFISH_FILTER=<name>` | How the picture is enlarged: `bicubic` (default, keeps every original pixel exact), `nearest` (sharp blocks), `bilinear` (soft), `xbr` (redraws edges as smooth curves). |

A script is a list of `frame:action:arg` steps separated by `;` (frames count rendered
frames from launch):

- `click:x,y` — left click at screen coordinates (0..639, 0..479)
- `type:text` — typed characters (trailing spaces at the very end of the script are trimmed)
- `vk:13` — a key press by Windows virtual-key code (13 = Enter)
- Test setup (not game input): `shells:n` (player's shells), `levels:n` (first n levels
  done), `finished:n` (adventure beaten n times), `stories:hex` (unlocked stories),
  `ending:3,7,12` (open the ending as if those pets were lost)

Example: create a player named Tester, open the Adventure, continue past the instructions,
and take a screenshot in the first tank:

```
set WINFISH_NO_SAVE=1
set WINFISH_SCRIPT=200:click:300,430;260:type:Tester;262:vk:13;400:click:465,85;700:click:318,432
set WINFISH_SNAPSHOT=1100:tank.png
target\release\winfish_rs.exe "C:\path\to\Insaniquarium Deluxe"
```

To play step by step: run with a snapshot, look at the picture, add the next clicks to the
script, run again (with `WINFISH_FIXED_STEPS=1` the same script gives the same game).


## Known differences from the original

- Links (registration page, Options web link) are logged, not opened in a browser.
- Update checks always fail (no network access).
- Registration codes are not verified (the Steam version starts registered).
