# Rhino for the Saitek X-55 HOTAS

Rhino is a Windows desktop app for the X-55 stick and throttle. Monitor all 11 analog controls, assign keyboard shortcuts across three modes, measure jitter, adjust LED brightness, and edit hardware response curves. Games use the two physical controllers directly.

**[Download Rhino beta for Windows x64](https://github.com/mrmadx683/rhino-stick/releases/download/v0.1.0-beta.1/Rhino.zip)** · [Release notes](https://github.com/mrmadx683/rhino-stick/releases)

## Getting started

1. Extract **Rhino.zip** to a writable folder. The GitHub source archives do not include the Windows executables.
2. Connect the stick and throttle, then open **rhino-gui.exe**. Move the throttle once to synchronize its readings.
3. Bind the two physical Saitek devices in your game. If you previously used a virtual joystick, reassign those bindings.

No vJoy installation is required. Rhino leaves existing drivers and HidHide settings alone. Editing native axis response curves requires the original Mad Catz X-55 software and Saitek drivers. See [Requirements and recovery](#requirements-and-recovery) before writing device settings.

## Using the desktop app

Keep the four release files together. Shortcuts and remembered LED levels are stored in `%LOCALAPPDATA%\Rhino`. Back up `profiles.json` before replacing a previous installation.

The top bar shows both connection states and the active mode. In the input monitor, a small turquoise dot marks a button with an assignment in at least one mode. A solid highlight shows a held button. Amber marks the current position of the mode dial. In the shortcut grid, **S** means stick and **T** means throttle.

### Button shortcuts

1. Open **Button shortcuts**. Press a control on the X-55, then type the shortcut. The editor jumps to the active M1, M2 or M3 cell. You can also click any cell or number in the button monitor. If the dial has no reading, move the throttle to sync it before assigning by physical press.
2. Repeat for the next button. Right-click a cell to clear it, or use Backspace during capture. Esc cancels. **Undo** reverses the last edit. **Assigned only** filters the list.
3. For momentary actions, optionally select **Tap only** before enabling shortcuts. Each press sends an 80 ms pulse even if a switch stays on. Leave this off for actions that need a sustained hold.
4. Click **Enable shortcuts**, switch to the game and press a mapped button there. That first press sends the shortcut and locks output to the foreground application's process. Keep Rhino open or minimized. Stop and re-enable to link a different game. Output starts off each time Rhino opens.

Shortcuts follow the button hold. Changing mode or leaving the game releases the keys. The original physical button still reaches the game. Clear conflicting joystick actions there. A game that ignores simulated keyboard input may not respond. Do not run another mapper for the same buttons.

The grid covers 14 stick buttons, 32 throttle buttons and 8 stick hat directions. Throttle buttons 32–34 select modes. The same shortcut can be used in multiple cells. Changes save automatically to `%LOCALAPPDATA%\Rhino\shortcuts.json` separately from local axis profiles. The old virtual numbers in profiles.json have no keyboard equivalents assigned by default.

### Editing several shortcuts

Choose **Select multiple** or Ctrl-click a cell to start selecting. Click cells across M1, M2 and M3, press physical buttons, or click a row name to select all three modes. Click **Bind key** and type the new key or chord once. **Delete** clears the selected cells. **Undo** restores the entire previous edit. Esc cancels capture or selection.

### Anti-jitter

Move the throttle once to sync. Leave the stick centered and all controls still, then click **Measure for 4 seconds**. The scan counts only actual reports on each controller. The displayed min, max and span include spikes. A median of three samples rejects isolated spikes before calculating the steady range. Too few reports or movement over 10% of travel skips filtering. A silent throttle can show zero reports.

The scan enables session filters for noisy axes. Compare **Raw** and **Filtered** on the Anti-jitter tab. The local curve preview uses filtered values while calibration and the physical meters retain raw readings. The checkbox toggles a filter, and **Reset filters** clears the local results.

Games read the physical controllers directly. For sustained noise near center on S curves or near zero on J curves, **Review dead band** reads the current native settings and proposes an estimate. Check the change and confirm **Apply to device** only if the loss of fine travel is acceptable. Measure again afterward. Dead bands cannot filter random spikes across the full range. Local filtering and resetting filters do not change hardware.

### LED lighting

Open **LED lighting** to read each controller's current brightness. Drag a slider and release it, or click a preset from **Off** to **Full**. Check **Adjust together** to send the next change to both connected devices. **Refresh** reads both levels again.

The X-55 supports 0–100% brightness. The lighting controls communicate directly with each device over HID and verify its reply. They do not change RGB colors or save the controller's other settings to EEPROM.

**Remember current levels** stores the displayed device readings in `%LOCALAPPDATA%\Rhino\lighting.json`. Rhino restores those levels when it starts or detects a reconnection. Click **Forget** to stop restoring them. This leaves the current lighting unchanged.

### Axes

* **Physical axes** shows all eleven controls. The throttle may stay silent until you move a control. The live trace shows the values the device reports.
* **Device settings** reads Stick X on startup. For another axis, select it and click **Read from device**. Adjust the S or J curve, dead band, curvature, or input and output saturation. **Apply to device** asks for confirmation before changing that axis for all games. Center is preserved. The two mini-stick axes support monitoring and local preview only.
* **Local preview & calibration** lets you measure travel, edit curves, and save three profiles. The preview uses the input already reported by the controller. Its mathematical curves, legacy button mappings and calibration stay local. Turning the mode dial selects keyboard assignments without uploading hardware settings. Legacy profiles are expanded to eleven controls in memory and only updated on disk when saved.

## Requirements and recovery

Monitoring uses Windows HID. Hardware settings additionally use Windows PowerShell 5.1, the installed Saitek control and bulk drivers and the original assemblies in
`C:\Program Files\Mad Catz\X-55 Rhino`. Keep the original software installed. Close its profiler before accessing settings. No vendor binaries are bundled here.

Rhino reads the current curve before applying a change and saves the previous settings in
`%LOCALAPPDATA%\Rhino\Backups` with a UTC timestamp and axis name. After upload it checks the device response. If an upload times out or verification fails, read the axis again before retrying. Changes are not automatically rolled back. Restore the corresponding JSON backup with the CLI command below, using the same axis. Hardware writes have not been verified on a live device.

## Command line

Run from the folder containing rhino.exe in PowerShell.

```powershell
.\rhino.exe list-devices
.\rhino.exe led
.\rhino.exe run --seconds 10
.\rhino.exe buttons --seconds 10
.\rhino.exe native-read stick_x --out stick_x.json
```

To change live brightness, use `rhino.exe led stick 25`, `rhino.exe led throttle 50`, or `rhino.exe led both 0`. Omit the percentage to query a device. The CLI leaves remembered desktop settings alone.

To explicitly apply the settings in a saved file to the physical stick X axis, use

```powershell
.\rhino.exe native-apply stick_x --settings stick_x.json --confirm
```

Native sources are `stick_x`, `stick_y`, `stick_twist`, `throttle_left`, `throttle_right`, `aux_z`, `aux_rx`, `aux_ry` and `aux_rz`. Hardware settings files contain one axis and use a separate format from profiles.json. Curvature ranges from -100 to 100 percent. Dead band must be below X saturation. Both saturation values range from 0.1 to 100 percent. The center field is informational.

## Building on Windows

Use the Rust MSVC toolchain and Visual Studio C++ build tools. The native helper in scripts/native.ps1 is embedded at compile time.

```powershell
cargo test --workspace
cargo build --release -p rhino-app -p rhino-gui
.\target\release\rhino-gui.exe
```

The stick is USB 0738:2215 and the throttle is 0738:A215. MI_00 carries game input, MI_02 handles control requests, and MI_01 carries bulk curve uploads. The settings bridge delegates the upload protocol to the original AxisCurveManager. No custom kernel driver or firmware changes are required.


### Experimental direct reads and offline curves

Build the CLI from this branch with `cargo build --release -p rhino-app`.
Close other X-55 settings tools and run from the repository root:

```powershell
.\target\release\rhino.exe hid-read stick_x --out stick-x.json
.\target\release\rhino.exe curve-table stick_x --settings stick-x.json --out stick-x.bin
```

The first command sends a read request over MI_02 without loading the Saitek
assemblies. It needs an accessible control interface. The second runs offline
and creates a big-endian sample table (131072 bytes for Stick X). Use the same
axis for both commands, since the JSON has no axis identifier. Both commands
refuse to overwrite files. Neither changes settings or saves to EEPROM.
The table is experimental and has not been verified against a hardware capture.
The GUI and native-apply still use the original settings bridge.
