# Rhino for the Saitek X-55 HOTAS

[**Download Rhino 1.0.20 for Windows x64**](https://github.com/mrmadx683/rhino-stick/releases/download/v1.0.20/Rhino-1.0.20-Windows-x64.zip) · [Release notes](https://github.com/mrmadx683/rhino-stick/releases/tag/v1.0.20) · [Driver setup](#driver-setup)

Rhino helps you get an X-55 stick and throttle working on Windows, then tune how they feel in your game. It uses the physical controllers and the HID and WinUSB drivers included with Windows. You don't need the Saitek software, vJoy, or a separate runtime.

## First flight

1. Extract the ZIP and run **Rhino.exe**. Connect the stick, throttle, or both.
2. Move each controller once. Look for **Live** at the top and press a button to see it light up in the input monitor.
3. Open **Setup help → Game Controllers** to check the axes in Windows. If a device is missing, see [Driver setup](#driver-setup).
4. Bind your physical axes in the game. For extra commands, use **Button shortcuts** and keep Rhino running.

Upgrading from the beta? Close the old app first. Your saved keyboard assignments stay in your Windows user profile.

![Button assignments across three throttle modes and the live input monitor](docs/images/shortcuts.png)

*Screenshots show a development build. The public version omits the local Log throttle tool.*

## If Rhino won't open

Rhino checks both controllers before opening its window. You can start it with either controller unplugged. If the window fails to open, check the Windows error dialog or paste `%LOCALAPPDATA%\Rhino\startup.txt` into File Explorer to see the latest startup report.

If the error mentions OpenGL, check the graphics driver for your PC or graphics card. Virtual machines can lack OpenGL support even when the host runs Rhino.

To check the controllers without starting the graphics interface, open a terminal in the app folder and run `.\Rhino.exe --check`. This lists Windows interfaces without testing movement or changing drivers. It replaces the latest report, so save any previous error first.

## Driver setup

**Just want to fly?** If your axes and buttons work in Windows, bind the stick and throttle in your game. You can skip driver setup. WinUSB is only needed to apply hardware curves, dead zones and saturation.

### 1. Check that Windows sees your controls

1. Plug in the stick, throttle or both. Open **Rhino → Setup help**.
2. Move the stick and both throttle levers. **Connected. Move a control to test.** means Rhino is waiting for input. Look for **Receiving input** on each controller you plugged in.
3. Select **Game Controllers**, choose the X-55 stick or throttle, then open **Properties → Test**. Move an axis and press a button. Repeat for the other controller if connected.

![Setup help with Native driver setup at the top, the stick receiving input and the throttle waiting for movement](docs/images/setup-help.png)

If a controller is missing, close other controller tools, plug it directly into the PC and click **Check again**. If it still doesn't respond, check **MI_00** below.

### 2. Find the row for the feature you need

Open **Setup help → Native driver setup**. Scroll to the top of Setup help if you can't see the button. Opening the list only checks drivers. Find **X-55 STICK** or **X-55 THROTTLE** first, then choose the row in that section.

| What you want to do | Row to check | Button to use if offered |
| --- | --- | --- |
| Get axes and buttons working in games | MI_00 · Game input | **Set up Microsoft HID** |
| Apply curves, dead zones or saturation | MI_01 · Hardware curves | **Set up WinUSB** |
| Adjust LEDs or read current curves | MI_02 · LEDs & control | **Set up Microsoft HID** |

**Before setup** — If **MI_01** says **No driver · Install WinUSB**, game input can still work. The upper **Set up WinUSB** button is for the stick. The lower one is for the throttle. Only set up the controllers you want to adjust.

![Native driver setup showing separate Set up WinUSB buttons on the stick and throttle MI_01 rows](docs/images/winusb-setup.png)

### 3. Change only the row that needs setup

1. Close games and stop Rhino shortcuts. For example, to apply a stick dead zone, find **X-55 STICK → MI_01** and click **Set up WinUSB** if offered. Leave the throttle alone unless you want to configure it too.
2. Approve the Windows prompt. Rhino backs up the current driver selection before switching. Keep the controller plugged in while it works.
3. If Rhino requests a reconnect, unplug **only that controller**, wait five seconds and reconnect it to the same USB port. Click **Rescan** and check for **Ready**. If Windows requests a restart, save your work first.
4. For hardware curves, open **Device curves**, select an axis and click **Read from device**. Look for **WinUSB ready**. For game input, repeat the Windows test in step 1.

**After setup** — Look for **Ready** on the row you changed. This example shows both controllers fully configured. Scroll down if you can't see **Rescan**.

![Native driver setup showing all three rows Ready for each controller and Rescan at the bottom](docs/images/driver-setup.png)

If the row isn't **Ready** and there's no **Set up** button, check the message on that row. Rhino skips unknown drivers, duplicate devices and conflicting registrations. Don't change a USB hub or parent device.

### Undo a driver change

Use **Roll back** only to undo a previous change. Reconnect the controller to the original USB port and choose **Roll back** on the same row. The original driver package must still be installed, and Windows may still block an older driver. **Roll back · none** removes WinUSB and resets that interface's settings.

## Button shortcuts

Press a physical button to select its cell, then type the key or combination. The throttle dial selects M1, M2 or M3. Right-click to clear a cell. Use **Select multiple** to bind or delete several assignments together. **Undo** reverses the last edit.

Choose **Enable shortcuts**, switch to your game and press a mapped control. That first press links shortcuts to the foreground application. Stop and re-enable to switch games. **Tap only** sends a short press for switches that stay on. Games still receive the original physical buttons, so check for duplicate bindings.

## Which changes reach the game?

| Control | Effect |
| --- | --- |
| Preview & calibration | Shows a local response curve. Moving a slider here leaves game input unchanged. |
| Measure jitter | Measures movement at rest and suggests a dead zone for review. |
| Device curves | **Apply to device** updates the physical axis for all games after confirmation. |
| Windows calibration | Checks Windows calibration and lets you back up, reset or restore it for one controller. |

![Stick X calibration, live input and response curve preview](docs/images/calibration.png)

For a noisy axis, let it rest during the four-second **Measure jitter** scan. Review the proposed dead band, then use **Device curves** to adjust dead zone, curvature and saturation. Nine axes support hardware curves. The two mini-stick axes support monitoring and preview only.

Close other controller editors before applying changes. Keep the controller connected until verification finishes. Rhino saves the original settings and checks the device response twice. To undo, select the same axis and port, choose **Load last backup** and confirm **Apply to device**. Closing Rhino does not undo hardware changes. Persistence after power loss is unverified.

## LED lighting

Set the stick and throttle separately or choose **Adjust together**. Rhino remembers each verified adjustment, including **Off**, and restores it on launch or reconnect. Use **Remember current levels** to save existing brightness without moving a slider. **Forget** stops restoration until you save or adjust brightness again.

![Independent stick and throttle brightness sliders and presets](docs/images/lighting.png)

## Settings and recovery

Open `%LOCALAPPDATA%\Rhino` in File Explorer. Keep the **DriverBackups**, **WindowsCalibration** and **Backups** folders if you plan to restore earlier settings. If a backup is missing, reconnect the controller to its original USB port.

## Build from source

On Windows x64, install Rust with the MSVC toolchain, Visual Studio C++ Build Tools and the Windows SDK. Run `cargo test --workspace --locked` to test the workspace and `scripts\build-standalone.cmd` to create `target\standalone\Rhino-X55.exe`.

For protocol details see [USB transfers](docs/x55-bulk.md), [HID command 5](docs/x55-hid-command-5.md) and [persistence research](docs/x55-persistence.md).
