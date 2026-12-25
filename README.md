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

Game input works without WinUSB. To apply hardware curves and dead zones, set up WinUSB on **MI_01** for each controller you want to adjust.

### 1. Check game input

Open **Setup help** and move each connected controller. **Receiving input** means Rhino is getting reports from that controller. Choose **Game Controllers** to test the axes and buttons in Windows. Lighting and hardware curves use separate interfaces.

![Setup help showing both controllers receiving input and the Game Controllers button](docs/images/setup-help.png)

### 2. Check the driver for the feature you need

Close games and stop shortcuts. Scroll to the top of **Setup help** and select **Native driver setup**. The scan is read-only. Find your device under **X-55 Stick** or **X-55 Throttle**.

| If you need… | Check this row | Windows driver |
| --- | --- | --- |
| Axes and buttons in games | MI_00 · Game input | Microsoft HID |
| Hardware curve and dead zone changes | MI_01 · Hardware curves | WinUSB |
| LED control and curve readings | MI_02 · LEDs & control | Microsoft HID |

![Native driver setup showing Ready rows for the stick and throttle and available rollback buttons](docs/images/driver-setup.png)

The visible rows are already **Ready**. Leave them alone. **Roll back** means a backup is available. The numbered INF filenames vary by PC. Scroll down to see the throttle’s **MI_02** row and **Rescan**.

### 3. Switch a driver if needed

Choose **Set up** on the affected row and approve the Windows prompt. Rhino verifies the device and saves a local backup before switching one interface. If prompted, unplug just that controller, wait five seconds, reconnect it to the same port and click **Rescan**. Windows may need a restart if the old driver stays loaded.

**Roll back** restores the previous binding using the original port and matching package in the Windows Driver Store. A previously blocked driver may still be blocked. Rolling back to **none** removes WinUSB and resets that interface's settings. Rhino skips unknown drivers, duplicate matches and conflicting USB registrations.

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
