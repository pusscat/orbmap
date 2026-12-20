# orbmap

A small open-source replacement for Razer Synapse's keybind editor for the
**Razer Orbweaver Chroma** (USB `1532:0207`), for Windows and Linux.

- Visual editor of the keypad; press a key on the device to select it
- **Quick map:** step through keys 01–20 and map each by pressing a key or
  combo on your keyboard
- Remap to any key, key combo (e.g. Ctrl+Shift+F5), mouse button, or F13–F24
- Macros (tap / press / release / delay)
- **Hypershift** layer (hold a key for a second set of bindings)
- Multiple profiles, with keys to cycle or jump between them
- Changes apply instantly and auto-save to a plain TOML file
- `orbmap run` remaps in the background without a window

Lighting is not handled. On Linux use [OpenRazer](https://openrazer.github.io/)
or Polychromatic. On Windows the Chroma SDK service can stay installed.

## How it works

orbmap takes exclusive control of the Orbweaver's keys, so other programs no
longer see them directly. It then sends whatever each key is bound to through
a virtual device. Other keyboards are not affected.

| | Capture | Output |
|---|---|---|
| Linux | evdev exclusive grab | uinput virtual keyboard and pointer |
| Windows | [Interception](https://github.com/oblitum/Interception) driver | Interception (keys), SendInput (mouse buttons) |

Bindings are keyed by what the device sends by default:

```
01 Grave     02 1   03 2   04 3   05 4
06 Tab       07 Q   08 W   09 E   10 R
11 CapsLock  12 A   13 S   14 D   15 F
16 LeftShift 17 Z   18 X   19 C   20 V
Thumb button = LeftAlt   D-pad = arrow keys   thumb bar = Space
```

See [config.example.toml](config.example.toml) for the file format.

### Quick map

Click **⚡ Quick map keys 01–20** to set up the whole keypad in one pass. The
highlighted key gets whatever you press next on your keyboard: a key, a combo
like Ctrl+Shift+F1, or a modifier on its own (press and release Shift). It
then moves on to the next key.

- Press the highlighted key on the Orbweaver to skip it. Press any other
  Orbweaver key, or click one on screen, to jump to it.
- **Back**, **Skip** and **Reset to default** do what they say.
- **Done** keeps your changes. **Cancel** undoes everything from this quick
  map.
- Quick map edits whichever layer is selected, base or Hypershift.
- While quick map is running, the Orbweaver's keys only move the highlight.
  They don't type anything.

## Windows setup

1. **Quit Razer Synapse** or uninstall it. If Synapse keeps remapping the
   device, both remaps stack. Removing it also clears any Synapse profile
   that is still applied.
2. **Install the Interception driver** (one time, needs admin and a reboot):
   - Download `Interception.zip` from
     <https://github.com/oblitum/Interception/releases/latest> and extract it.
   - In an **administrator** terminal, run
     `"command line installer\install-interception.exe" /install` and reboot.
   - Copy `library\x64\interception.dll` next to `orbmap.exe`.
3. Run `orbmap.exe`. The status bar should say *Remapping active* after you
   press a key on the Orbweaver.

**Start at login:** press Win+R and enter `shell:startup`. In that folder,
create a shortcut with the target `"C:\path\to\orbmap.exe" run`. Don't run the
GUI and `run` at the same time, or every key will be remapped twice.

**Uninstall the driver:** run `install-interception.exe /uninstall` as admin,
then reboot.

## Linux setup

```sh
sudo cp packaging/linux/70-orbmap.rules /etc/udev/rules.d/
echo uinput | sudo tee /etc/modules-load.d/uinput.conf
sudo modprobe uinput
sudo udevadm control --reload && sudo udevadm trigger
# unplug and replug the Orbweaver, then log out and back in
orbmap
```

**Start at login:** copy the binary to `~/.local/bin/orbmap`, then run:

```sh
cp packaging/linux/orbmap.service ~/.config/systemd/user/
systemctl --user enable --now orbmap
```

If the service is running, the GUI can't grab the device and its status bar
says so. You can still edit in the GUI, and the service reloads the config
file within a second of each save. The only thing you lose is selecting keys
by pressing them on the device. For that, stop the service with
`systemctl --user stop orbmap` while you use the GUI.

The GUI needs OpenGL and the usual X11/Wayland libraries. On Debian or Ubuntu
that's `libxkbcommon-x11-0 libgl1`, which are usually already installed.

## Releases

Prebuilt Linux and Windows binaries are on the
[releases page](https://github.com/pusscat/orbmap/releases). Pushing a `v*`
tag builds both and attaches them to that release
([.github/workflows/release.yml](.github/workflows/release.yml)).

```sh
git tag -a v0.2.0 -m "orbmap v0.2.0" && git push origin v0.2.0
```

## Building

Install Rust from <https://rustup.rs>, then:

```sh
cargo build --release      # binary: target/release/orbmap(.exe)
cargo test
```

- **Linux:** no extra build dependencies.
- **Windows, MSVC toolchain:** the standard setup with Visual Studio Build
  Tools.
- **Windows, GNU toolchain:** rustup's bundled MinGW lacks an assembler, so
  install a full MinGW-w64 as well. For example
  `winget install BrechtSanders.WinLibs.POSIX.UCRT`, or MSYS2's
  `mingw-w64-ucrt-x86_64-toolchain`.

The Windows .exe only needs `interception.dll` beside it. No other runtime is
required.

## Commands

```
orbmap [--config PATH]          open the editor (remaps while open)
orbmap run [--config PATH]      remap without a window, reload on config change
orbmap devices                  list input devices / Interception keyboards
orbmap config-path              print the config location
```

Config location: `%APPDATA%\orbmap\config.toml` on Windows,
`~/.config/orbmap/config.toml` on Linux.

## Other devices

Add more `"vendor:product"` ids to `devices` in the config. Other Razer
keypads such as the Tartarus should work, but the on-screen layout only
matches the Orbweaver. Keys bound off-layout show up under *Other bound keys*
and can be selected by pressing them.

## Known limits

- The Pause key can't be sent on Windows (it uses a special scan code
  sequence).
- No per-application automatic profile switching yet.
- Macros play at a fixed pace, with an 8 ms gap between events plus your
  delays.

## License

BSD 3-Clause. See [LICENSE](LICENSE). The Interception driver and
`interception.dll` are not part of this repository and have their own
license.
