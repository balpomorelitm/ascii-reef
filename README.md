<p align="center">
  <img src="docs/demo.gif" width="720"
       alt="A clownfish drawn in text characters swims up to the screen, looks out and turns back to its anemone">
</p>

# ASCII Reef

![Version 1.0.0](https://img.shields.io/badge/version-1.0.0-orange)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
![Windows 10/11, x64 and ARM64](https://img.shields.io/badge/Windows-10%20%7C%2011%20(x64%2C%20ARM64)-0078D4)
[![CI](https://github.com/SysAdminDoc/ascii-reef/actions/workflows/ci.yml/badge.svg)](https://github.com/SysAdminDoc/ascii-reef/actions/workflows/ci.yml)

A Windows port of [ASCII Reef](https://github.com/a0s/ascii-reef), the macOS screen saver created by [a0s](https://github.com/a0s). A clownfish lives in a sea anemone, all of it drawn in text characters, while a slow underwater ambient loop plays. The fish, the anemone, the way characters are picked and the music are all a0s's design.

Nothing in it is a video. The fish and the anemone are simulated every frame, drawn into a grid of character cells and put on screen with Direct3D 11, so the fish never swims the same way twice. Now and then it comes right up to the glass, looks at you for a few seconds and swims back. In full screen, adjacent displays share a reef and one fish can swim from one screen to the next. With stacked displays, the reef is rooted on the lower screen and a few strands reach into the upper one.

A violet-tipped sea slug grazes between two mossy rocks beside the anemone. A smaller, pink-tipped visitor leaves its shelter for a 20–40 second walk, then spends one to three minutes in cover. Look for the tips of their backs as they pass behind a stone.

<p align="center">
  <img src="docs/screenshot.png" width="820" alt="The fish close to the screen, side on, in front of the anemone">
</p>

## Install

Download `AsciiReef-Setup-1.0.0.exe` from the [latest release](https://github.com/SysAdminDoc/ascii-reef/releases/latest) and run it. It copies `AsciiReef.scr` into `C:\Windows\System32`, where Windows looks for screen savers, and opens Screen Saver Settings with ASCII Reef already picked. It also puts `AsciiReef.exe` in `C:\Program Files\ASCII Reef` for the [live wallpaper](#live-wallpaper), with an **ASCII Reef wallpaper** shortcut in the Start menu. The installer isn't signed, so SmartScreen may stop it the first time. Click **More info**, then **Run anyway**.

You can skip the installer, too. Download `AsciiReef.scr` from the same release (`AsciiReef-arm64.scr` on a Snapdragon or other ARM PC), right-click it and choose **Install**.

The camera interactions are available in a [build from this fork](#build).

It needs 64-bit Windows 10 or 11 on an Intel, AMD or ARM processor. The installer picks the native build for your PC. To remove it, uninstall **ASCII Reef** in **Settings → Apps → Installed apps**. If it was your screen saver, Windows goes back to having none. A running wallpaper closes, and it won't start with Windows anymore.

## Turn it on

Open **Settings → Personalization → Lock screen** and click **Screen saver**. Pick **ASCII Reef**, set the wait time and click **OK**. **Preview** shows it full screen right away. Moving the mouse or pressing a key ends it.

## Options

**Settings...** in that window has these options:

- **Play ambient music.** On by default. The small preview box never plays it.
- **Volume.**
- **Quiet hours.** On by default from 22:00 until 08:00. Edit **From** and **Until** to change the quiet period. Hold Shift to adjust by one minute. The music stops at the start time and can resume at the end time, even if the saver is still running. The schedule follows the Windows clock and can cross midnight. Equal times make the quiet period empty.
- **Show the status line.** That's the `tail 1.3 Hz   speed 0.46   chars 3995` readout in the top left corner.
- **Frame rate.** 30 frames per second by default, or 60 for smoother motion at the cost of more power. The fish moves at the same speed either way. The preview box stays at 30.
- **Colors.** The reef's own colors, or the whole picture in one phosphor color (green, amber or white) like an old terminal.
- **Character size.** At 100% a landscape screen gets about 60 rows of text, whatever its resolution. Go up to 200% for fewer, bigger characters, or down to 50% for finer detail on a large monitor. Characters never get narrower than 4 pixels, so on a small screen the lowest settings can look the same.
- **Use the camera to react to movement.** Off by default. As you pass, the fish follows with its eyes and sometimes swims up to greet you. A sudden close movement makes it dart away. The camera runs during the full-screen saver or the `/w` test window. Windows and the camera control the camera light. Frames are processed in memory on your PC and are never saved or sent. The reef keeps animating normally if the camera is unavailable.

<p align="center">
  <img src="docs/settings.png" width="440" alt="ASCII Reef settings: Play ambient music on, volume at 60 percent, Show the status line on, frame rate 30 fps, Reef colors, character size 100 percent, and a Done button">
</p>

They're saved for your user account under `HKEY_CURRENT_USER\Software\AsciiReef` and apply the next time the screen saver starts. The live wallpaper picks them up right away. The window works from the keyboard as well (Tab, the arrow keys, Space, Enter and Escape).

On a laptop running on battery, ASCII Reef draws 15 frames per second and leaves the music off, whatever the settings say. Both come back when you plug it in. The environment variable `ASCIIREEF_BATTERY=1` saves power the same way on mains power, and `0` keeps your settings on battery too.

## Feed the fish

With camera interaction on, hold your thumb and index finger together near the top of the camera's view for about half a second. Keep both fingertips in view. When the fish looks up, separate your fingers to drop a few flakes. The fish swims over to eat them. Give it a moment before offering more.

After a few calm encounters in the same session, the fish comes over more readily. Hand tracking uses the models embedded in the saver and Windows Machine Learning. If the hand models are unavailable, the fish can still react to movement.

## Live wallpaper

The reef can also sit on your desktop, behind the icons, with a fish on every monitor. Open **ASCII Reef wallpaper** from the Start menu or run `AsciiReef.exe /wallpaper`. It never plays music. A monitor that a maximized or full-screen window covers stops drawing until you can see it again. The whole wallpaper rests while the PC is locked, and also while your session is in the background (you switched to another account, or a Remote Desktop connection dropped).

Right-click its tray icon for these:

- **Pause** freezes the picture where it is.
- **Settings...** opens the same settings as the screen saver.
- **Start with Windows** brings it back each time you sign in. You can also turn that off on Task Manager's **Startup apps** page. It's grayed out when the wallpaper runs from `AsciiReef.scr`, because Windows always starts a `.scr` file as a screen saver and drops anything after its name.
- **Quit**.

If Explorer restarts, the wallpaper waits for the new desktop and carries on.

## How it works

Everything is drawn into a small depth-buffered rasterizer whose pixels are text cells. A 1080p monitor gets a grid of 214 by 60 characters at the usual size.

Characters are picked the way you'd pick them by hand. A filled surface takes a glyph from a light-to-heavy ramp, `-=+#@&%8BQ$` on the fish and `.:;io08` on the anemone. Anything thin, such as a fin ray or the outline of an arm, takes the stroke that runs in its direction (`|`, `/`, `\` or `-`).

| File | What's in it |
| --- | --- |
| `src/cellbuffer.rs` | The rasterizer. It fills triangles, draws strokes and finds the rim of each shape. |
| `src/fish.rs` | The clownfish. Where it wants to go, how each tail beat pushes it, the bending body, the face and the fins, which are drawn as single rays. |
| `src/anemone.rs` | The anemone. Each arm is a chain of points that sways in the surge, springs back and moves out of the fish's way. |
| `src/scene.rs` | Light shafts, sand, drifting specks, bubbles and sea fans, plus the step that turns shaded cells into characters. |
| `src/gpu.rs`, `src/shader.hlsl` | One full-screen Direct3D 11 pass that looks each pixel up in a DirectWrite glyph atlas (`src/atlas.rs`) and adds a soft glow. A phosphor color is applied there too. |
| `src/saver.rs` | The screen saver itself: every monitor, the preview box, and the frame loop. |
| `src/camera.rs`, `src/hand.rs`, `src/gesture.rs` | Webcam motion, hand landmarks and the pinch-and-release gesture. |
| `src/wallpaper.rs` | The live wallpaper. It finds the window behind the desktop icons, runs the tray icon and Start with Windows, and notices covered monitors. |
| `src/config.rs` | The settings window. |

A frame of the simulation takes about 1 ms of CPU. At the 50% character size there are up to four times as many cells, and it takes about 2.5 ms.

## The music

`assets/ambient.m4a` isn't a recording. `tools/music/main.swift` generates it from slow pads in D minor over a low drone, filtered noise for the water, a few glassy notes, bubbles, and a distant call now and then, all in a large reverb. The loop is 192 seconds long and periodic, so it repeats without a seam.

`tools\music\make-music.ps1` renders it again (it needs [Swift for Windows](https://www.swift.org/install/windows/) and ffmpeg). Change the seed or the chords in the source for a different piece, then rebuild the screen saver, which carries the loop inside it.

## Build

You need Rust with the MSVC toolchain (the default from [rustup](https://rustup.rs), which also asks for the Visual Studio C++ Build Tools). The ARM64 build needs `rustup target add aarch64-pc-windows-msvc` and the MSVC ARM64 build tools, which the Visual Studio Installer lists under Individual components. The installer needs [Inno Setup 6](https://jrsoftware.org/isinfo.php) as well.

```powershell
.\build.ps1
```

That leaves `AsciiReef.scr` (x64), `AsciiReef-arm64.scr` and `AsciiReef-Setup-1.0.0.exe` in `dist`. Add `-NoInstaller` to stop after the `.scr` files.

| Command | Result |
| --- | --- |
| `target\release\AsciiReef.exe /s` | full screen, the way Windows starts it |
| `target\release\AsciiReef.exe /w` | in an ordinary window |
| `target\release\AsciiReef.exe /c` | the settings window |
| `target\release\AsciiReef.exe /wallpaper` | the live wallpaper |
| `cargo run --release --bin reef-render -- --out frame.png` | one frame as a PNG. `--text` prints it as text, and `--video start,seconds,fps` streams raw frames for ffmpeg. `--theme green` and `--char-size 150` match the options |
| `cargo test` | the unit tests |
| `parity\run.ps1` | checks the simulation against the original Swift code in `parity/swift`, frame by frame (needs Swift for Windows) |

To reproduce the two-monitor sea slug preview, pass `--size 3840x3600 --scale 1 --seam 1440 --char-size 75 --seed 88 --no-hud --video 92.5,30,24` to `reef-render`. The seam marks the top edge of the lower display.

Every push runs `cargo fmt --check`, `cargo clippy` and `cargo test` on GitHub. The parity check needs Swift, so it only runs locally.

## If something goes wrong

ASCII Reef writes problems to `%LOCALAPPDATA%\AsciiReef\AsciiReef.log`. Set the environment variable `ASCIIREEF_DEBUG=1` and it logs a lot more. `ASCIIREEF_WARP=1` draws with Windows' software renderer instead of the graphics card, which helps tell a driver problem from a bug. The music needs Media Foundation, so Windows N editions without the Media Feature Pack run without sound.

## Credits

ASCII Reef was created by [a0s](https://github.com/a0s) as a macOS screen saver ([a0s/ascii-reef](https://github.com/a0s/ascii-reef), MIT licensed). This project ports it to Windows. The look follows the ASCII aquarium clips posted by @ascii.lab.

The live wallpaper gets behind the desktop icons the way Gerald Degeneve described in [Draw Behind Desktop Icons in Windows 8+](https://www.codeproject.com/Articles/856020/Draw-Behind-Desktop-Icons-in-Windows-plus) and the way [Lively Wallpaper](https://github.com/rocksdanister/lively) does it on Windows 11 24H2. Its dark tray menu uses the uxtheme calls written up in [ysc3839/win32-darkmode](https://github.com/ysc3839/win32-darkmode).

## License

[MIT](LICENSE)
